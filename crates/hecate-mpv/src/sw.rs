//! The software route, for machines without a GPU (lavapipe VMs): mpv's software render API
//! (`MPV_RENDER_API_TYPE_SW`) into memory on a worker thread, uploaded into a wgpu texture and
//! drawn by an iced primitive inside iced's own frame, so iced clips and layers it like any
//! widget. Fine at 1080p, not at 4K (V0). iced never waits for a frame at a new size here: the
//! last frame is stretched until the new one is up (X0 finding 7).

use std::ffi::c_void;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use haiiro_iced::iced::Rectangle;
use iced_wgpu::graphics::Viewport;
use iced_wgpu::primitive;
use iced_wgpu::wgpu;

use crate::ffi;
use crate::player::{Event, Mpv};
use crate::render::RenderContext;
use crate::stats::Stats;

pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub stride: u32,
    pub data: Vec<u8>,
    pub seq: u64,
}

enum Cmd {
    Update,
    Resize(u32, u32),
    Quit,
}

pub struct Sw {
    tx: Sender<Cmd>,
    latest: Mutex<Option<Arc<Frame>>>,
    target: Mutex<(u32, u32)>,
    /// The size last asked for and when (for the resize latency).
    asked: Mutex<Option<((u32, u32), Instant)>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    pub(crate) stats: Arc<Stats>,
}

impl std::fmt::Debug for Sw {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sw")
    }
}

impl Sw {
    pub fn new(mpv: Arc<Mpv>, sink: Arc<dyn Fn(Event) + Send + Sync>) -> Result<Arc<Self>, crate::Error> {
        let (tx, rx) = mpsc::channel();
        let sw = Arc::new(Sw {
            tx: tx.clone(),
            latest: Mutex::new(None),
            target: Mutex::new((0, 0)),
            asked: Mutex::new(None),
            thread: Mutex::new(None),
            stats: Arc::new(Stats::default()),
        });
        let (init_tx, init_rx) = mpsc::sync_channel(1);
        let me = Arc::downgrade(&sw);
        let thread = std::thread::Builder::new()
            .name("mpv-sw".into())
            .spawn(move || {
                let mut params = [
                    ffi::param(ffi::PARAM_API_TYPE, ffi::API_SW.as_ptr() as *mut c_void),
                    ffi::end(),
                ];
                let mut rc = match unsafe { RenderContext::new(&mpv, &mut params) } {
                    Ok(rc) => rc,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };
                rc.set_update_callback(move || {
                    let _ = tx.send(Cmd::Update);
                });
                let _ = init_tx.send(Ok(()));
                run(rc, rx, me, sink);
                drop(mpv);
            })
            .map_err(|e| crate::Error::Mpv(e.to_string()))?;
        init_rx.recv().map_err(|e| crate::Error::Mpv(e.to_string()))??;
        *sw.thread.lock().unwrap() = Some(thread);
        Ok(sw)
    }

    /// The frame to show at `w`×`h` pixels; asks for one at that size when it changed.
    fn frame_for(&self, w: u32, h: u32) -> Option<Arc<Frame>> {
        let changed = {
            let mut t = self.target.lock().unwrap();
            let c = *t != (w, h);
            *t = (w, h);
            c
        };
        if changed {
            self.stats.geometry_changes.fetch_add(1, Relaxed);
            *self.asked.lock().unwrap() = Some(((w, h), Instant::now()));
            let _ = self.tx.send(Cmd::Resize(w, h));
        }
        self.latest.lock().unwrap().clone()
    }

    pub fn has_frame(&self) -> bool {
        self.latest.lock().unwrap().is_some()
    }

    pub fn quit(&self) {
        let _ = self.tx.send(Cmd::Quit);
        if let Some(t) = self.thread.lock().unwrap().take() {
            let _ = t.join();
        }
    }
}

fn run(
    rc: RenderContext,
    rx: Receiver<Cmd>,
    sw: std::sync::Weak<Sw>,
    sink: Arc<dyn Fn(Event) + Send + Sync>,
) {
    let mut seq = 0;
    while let Ok(cmd) = rx.recv() {
        let Some(sw) = sw.upgrade() else { break };
        let size = match cmd {
            Cmd::Quit => break,
            Cmd::Update => {
                let flags = rc.update();
                let target = *sw.target.lock().unwrap();
                if flags & ffi::UPDATE_FRAME == 0 || target.0 == 0 {
                    continue;
                }
                target
            }
            Cmd::Resize(w, h) => {
                // Only the latest size matters.
                if *sw.target.lock().unwrap() != (w, h) {
                    continue;
                }
                (w, h)
            }
        };
        let t = Instant::now();
        let Some(mut frame) = render(&rc, size.0, size.1) else {
            continue;
        };
        seq += 1;
        frame.seq = seq;
        {
            let mut asked = sw.asked.lock().unwrap();
            if let Some((a, at)) = *asked
                && a == (frame.w, frame.h)
            {
                *asked = None;
                sw.stats
                    .resized(at.elapsed(), std::time::Duration::from_micros(16_667));
            }
        }
        *sw.latest.lock().unwrap() = Some(Arc::new(frame));
        sw.stats.frame(t.elapsed());
        rc.report_swap();
        // iced redraws on this.
        sink(Event::Frame);
    }
}

fn render(rc: &RenderContext, w: u32, h: u32) -> Option<Frame> {
    let stride = (w * 4).div_ceil(64) * 64;
    let mut data = vec![0u8; (stride * h) as usize];
    let mut size: [i32; 2] = [w as i32, h as i32];
    let mut stride_sz: usize = stride as usize;
    let mut params = [
        ffi::param(ffi::PARAM_SW_SIZE, size.as_mut_ptr() as *mut c_void),
        ffi::param(ffi::PARAM_SW_FORMAT, ffi::SW_RGB0.as_ptr() as *mut c_void),
        ffi::param(ffi::PARAM_SW_STRIDE, &mut stride_sz as *mut _ as *mut c_void),
        ffi::param(ffi::PARAM_SW_POINTER, data.as_mut_ptr() as *mut c_void),
        ffi::end(),
    ];
    if let Err(e) = unsafe { rc.render(&mut params) } {
        tracing::warn!("mpv software render: {e}");
        return None;
    }
    Some(Frame {
        w,
        h,
        stride,
        data,
        seq: 0,
    })
}

// ---- the iced side ----------------------------------------------------------------------------

#[derive(Debug)]
pub struct SwPrimitive {
    pub sw: Arc<Sw>,
}

pub struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    format: wgpu::TextureFormat,
    texture: Option<(wgpu::Texture, wgpu::BindGroup, u32, u32)>,
    seq: u64,
}

const SHADER: &str = r#"
struct VOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs(@builtin(vertex_index) i: u32) -> VOut {
    var p = array<vec2<f32>, 4>(vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(-1.0, 1.0), vec2(1.0, 1.0));
    let v = p[i];
    var o: VOut;
    o.pos = vec4(v, 0.0, 1.0);
    o.uv = vec2((v.x + 1.0) * 0.5, (1.0 - v.y) * 0.5);
    return o;
}
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var s: sampler;
@fragment fn fs(i: VOut) -> @location(0) vec4<f32> {
    return vec4(textureSample(t, s, i.uv).rgb, 1.0);
}
"#;

impl primitive::Pipeline for Pipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("hecate-mpv"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hecate-mpv"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hecate-mpv"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("hecate-mpv"),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Pipeline {
            pipeline,
            layout,
            sampler,
            format,
            texture: None,
            seq: 0,
        }
    }
}

impl primitive::Primitive for SwPrimitive {
    type Pipeline = Pipeline;

    fn prepare(
        &self,
        p: &mut Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let scale = viewport.scale_factor();
        let w = (bounds.width * scale).round().max(1.0) as u32;
        let h = (bounds.height * scale).round().max(1.0) as u32;
        let Some(frame) = self.sw.frame_for(w, h) else {
            return;
        };
        if frame.seq == p.seq {
            return;
        }
        p.seq = frame.seq;
        let fmt = if p.format.is_srgb() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let reuse = matches!(&p.texture, Some((_, _, tw, th)) if *tw == frame.w && *th == frame.h);
        if !reuse {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("mpv frame"),
                size: wgpu::Extent3d {
                    width: frame.w,
                    height: frame.h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: fmt,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("hecate-mpv"),
                layout: &p.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&p.sampler),
                    },
                ],
            });
            p.texture = Some((texture, bind, frame.w, frame.h));
        }
        let (texture, ..) = p.texture.as_ref().unwrap();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &frame.data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(frame.stride),
                rows_per_image: Some(frame.h),
            },
            wgpu::Extent3d {
                width: frame.w,
                height: frame.h,
                depth_or_array_layers: 1,
            },
        );
    }

    fn draw(&self, p: &Pipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        if let Some((_, bind, ..)) = &p.texture {
            pass.set_pipeline(&p.pipeline);
            pass.set_bind_group(0, bind, &[]);
            pass.draw(0..4, 0..1);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Plays lavfi's test pattern through the software route and checks a frame arrives at the
    /// asked size with something drawn. Skipped where libmpv can't be opened.
    #[test]
    fn renders_frames_at_the_asked_size() {
        if let Err(e) = ffi::api() {
            eprintln!("skipped: {e}");
            return;
        }
        let mpv =
            Arc::new(Mpv::new(&[("hwdec", "no"), ("audio", "no"), ("loop-file", "inf")]).expect("mpv core"));
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        mpv.start_events(|_| {});
        let sw = Sw::new(
            mpv.clone(),
            Arc::new(move |e| {
                if matches!(e, Event::Frame) {
                    let _ = tx.lock().unwrap().send(());
                }
            }),
        )
        .expect("software render context");
        assert!(sw.frame_for(160, 90).is_none());
        mpv.command(&["loadfile", "av://lavfi:testsrc=size=320x240:rate=30"])
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        let frame = loop {
            let _ = rx.recv_timeout(Duration::from_millis(200));
            // The first render can come before the first decoded frame (black).
            if let Some(f) = sw.frame_for(160, 90)
                && f.data.iter().any(|&b| b > 32)
            {
                break f;
            }
            assert!(Instant::now() < deadline, "no drawn frame within 20 s");
        };
        assert_eq!((frame.w, frame.h), (160, 90));
        // A new size is rendered without waiting on iced.
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let _ = rx.recv_timeout(Duration::from_millis(200));
            if sw.frame_for(320, 180).is_some_and(|f| f.w == 320) {
                break;
            }
            assert!(Instant::now() < deadline, "no frame at the new size within 20 s");
        }
        assert!(sw.stats.snapshot().geometry_changes >= 2);
        sw.quit();
        mpv.stop_events();
    }
}
