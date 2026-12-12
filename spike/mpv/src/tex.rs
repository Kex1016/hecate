//! Routes B (copy) and C (software): mpv renders off screen on a worker thread, the frame is
//! uploaded into a wgpu texture and drawn by an iced shader primitive inside iced's own frame.
//! One surface, no subsurface; iced clips and layers it like any other widget.
//!
//! - `Copy`: libmpv's OpenGL render API into an FBO on a surfaceless EGL context, read back with
//!   `glReadPixels`. Full mpv rendering quality; costs one GPU->CPU->GPU copy per frame.
//! - `Sw`: libmpv's software render API (`MPV_RENDER_API_TYPE_SW`) into a CPU buffer.

use crate::gl::{self, Context};
use crate::mpv::{self, Mpv, OpenglFbo, OpenglInitParams, RenderContext};
use crate::stats::Stats;
use iced::Rectangle;
use iced::widget::shader::{self, Viewport};
use std::ffi::c_void;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SYNC_TIMEOUT: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Copy,
    Sw,
}

pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub stride: u32,
    pub data: Vec<u8>,
    pub seq: u64,
}

enum Cmd {
    Update,
    Resize(u32, u32, SyncSender<()>),
    Quit,
}

pub struct Tex {
    tx: Sender<Cmd>,
    latest: Mutex<Option<Arc<Frame>>>,
    target: Mutex<(u32, u32)>,
    stats: Arc<Stats>,
    wake: Box<dyn Fn() + Send + Sync>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl std::fmt::Debug for Tex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tex")
    }
}

impl Tex {
    /// `wake` asks iced for a redraw (a new frame is ready).
    pub fn new(kind: Kind, mpv: Arc<Mpv>, wl_display: *mut c_void, stats: Arc<Stats>, wake: impl Fn() + Send + Sync + 'static) -> anyhow::Result<Arc<Self>> {
        let wl = wl_display as usize;
        let (tx, rx) = mpsc::channel();
        let tex = Arc::new(Tex {
            tx: tx.clone(),
            latest: Mutex::new(None),
            target: Mutex::new((0, 0)),
            stats,
            wake: Box::new(wake),
            thread: Mutex::new(None),
        });
        let (init_tx, init_rx) = mpsc::sync_channel(1);
        let t2 = tex.clone();
        let thread = std::thread::Builder::new().name("mpv-tex".into()).spawn(move || {
            match Worker::new(kind, mpv, wl as *mut c_void, t2, tx) {
                Ok(mut w) => {
                    let _ = init_tx.send(Ok(()));
                    w.run(rx);
                }
                Err(e) => {
                    let _ = init_tx.send(Err(e));
                }
            }
        })?;
        init_rx.recv()??;
        *tex.thread.lock().unwrap() = Some(thread);
        Ok(tex)
    }

    /// Called from the primitive's `prepare` (window thread, right before iced draws the frame).
    /// Returns the frame to show.
    fn frame_for(&self, w: u32, h: u32) -> Option<Arc<Frame>> {
        let changed = {
            let mut t = self.target.lock().unwrap();
            let c = *t != (w, h);
            *t = (w, h);
            c
        };
        if changed {
            self.stats.geometry_changes.fetch_add(1, Relaxed);
            let (ack_tx, ack_rx) = mpsc::sync_channel(1);
            let t = Instant::now();
            if self.tx.send(Cmd::Resize(w, h, ack_tx)).is_ok() && ack_rx.recv_timeout(SYNC_TIMEOUT).is_err() {
                self.stats.late.fetch_add(1, Relaxed);
            }
            self.stats.sync_wait_us.lock().unwrap().push(t.elapsed().as_micros() as u64);
        }
        self.latest.lock().unwrap().clone()
    }

    pub fn quit(&self) {
        let _ = self.tx.send(Cmd::Quit);
        if let Some(t) = self.thread.lock().unwrap().take() {
            let _ = t.join();
        }
    }
}

struct Gl {
    ctx: Context,
    glow: glow::Context,
    fbo: Option<glow::Framebuffer>,
    tex: Option<glow::Texture>,
    size: (u32, u32),
}

struct Worker {
    kind: Kind,
    gl: Option<Gl>,
    rc: Option<RenderContext>,
    _mpv: Arc<Mpv>,
    tex: Arc<Tex>,
    seq: u64,
}

impl Worker {
    fn new(kind: Kind, mpv: Arc<Mpv>, wl_display: *mut c_void, tex: Arc<Tex>, tx: Sender<Cmd>) -> anyhow::Result<Self> {
        let (gl, mut rc) = match kind {
            Kind::Copy => {
                let ctx = Context::new(gl::PLATFORM_SURFACELESS_MESA, std::ptr::null_mut(), false)?;
                ctx.make_current(None)?;
                let glow = ctx.glow();
                *tex.stats.renderer.lock().unwrap() = ctx.renderer_string(&glow);
                let mut init = OpenglInitParams { get_proc_address: Some(gl::get_proc_address), get_proc_address_ctx: std::ptr::null_mut() };
                let mut params = [
                    mpv::param(mpv::PARAM_API_TYPE, mpv::API_OPENGL.as_ptr() as *mut c_void),
                    mpv::param(mpv::PARAM_OPENGL_INIT_PARAMS, &mut init as *mut _ as *mut c_void),
                    // For VA-API interop (mpv makes its VADisplay from it); the null param is ignored.
                    mpv::param(if wl_display.is_null() { mpv::PARAM_INVALID } else { mpv::PARAM_WL_DISPLAY }, wl_display),
                    mpv::end(),
                ];
                let rc = unsafe { RenderContext::new(&mpv, &mut params) }?;
                (Some(Gl { ctx, glow, fbo: None, tex: None, size: (0, 0) }), rc)
            }
            Kind::Sw => {
                *tex.stats.renderer.lock().unwrap() = "mpv software renderer".into();
                let mut params = [mpv::param(mpv::PARAM_API_TYPE, mpv::API_SW.as_ptr() as *mut c_void), mpv::end()];
                (None, unsafe { RenderContext::new(&mpv, &mut params) }?)
            }
        };
        rc.set_update_callback(move || {
            let _ = tx.send(Cmd::Update);
        });
        Ok(Worker { kind, gl, rc: Some(rc), _mpv: mpv, tex, seq: 0 })
    }

    fn run(&mut self, rx: Receiver<Cmd>) {
        while let Ok(cmd) = rx.recv() {
            match cmd {
                Cmd::Quit => break,
                Cmd::Update => {
                    let flags = self.rc.as_ref().unwrap().update();
                    let target = *self.tex.target.lock().unwrap();
                    if flags & mpv::UPDATE_FRAME != 0 && target.0 > 0 {
                        self.render(target);
                    }
                }
                Cmd::Resize(w, h, ack) => {
                    self.render((w, h));
                    let _ = ack.send(());
                }
            }
        }
        self.rc = None;
        if let Some(gl) = &self.gl {
            use glow::HasContext;
            unsafe {
                if let Some(f) = gl.fbo {
                    gl.glow.delete_framebuffer(f);
                }
                if let Some(t) = gl.tex {
                    gl.glow.delete_texture(t);
                }
            }
            let _ = gl.ctx.egl.make_current(gl.ctx.display, None, None, None);
        }
    }

    fn render(&mut self, (w, h): (u32, u32)) {
        let t = Instant::now();
        let frame = match self.kind {
            Kind::Sw => self.render_sw(w, h),
            Kind::Copy => self.render_gl(w, h),
        };
        let Some(mut frame) = frame else { return };
        self.seq += 1;
        frame.seq = self.seq;
        *self.tex.latest.lock().unwrap() = Some(Arc::new(frame));
        self.tex.stats.render_us.lock().unwrap().push(t.elapsed().as_micros() as u64);
        self.rc.as_ref().unwrap().report_swap();
        (self.tex.wake)();
    }

    fn render_sw(&mut self, w: u32, h: u32) -> Option<Frame> {
        let stride = (w * 4).div_ceil(64) * 64;
        let mut data = vec![0u8; (stride * h) as usize];
        let mut size: [i32; 2] = [w as i32, h as i32];
        let mut stride_sz: usize = stride as usize;
        let mut params = [
            mpv::param(mpv::PARAM_SW_SIZE, size.as_mut_ptr() as *mut c_void),
            mpv::param(mpv::PARAM_SW_FORMAT, mpv::SW_RGB0.as_ptr() as *mut c_void),
            mpv::param(mpv::PARAM_SW_STRIDE, &mut stride_sz as *mut _ as *mut c_void),
            mpv::param(mpv::PARAM_SW_POINTER, data.as_mut_ptr() as *mut c_void),
            mpv::end(),
        ];
        if let Err(e) = unsafe { self.rc.as_ref().unwrap().render(&mut params) } {
            eprintln!("mpv sw render: {e}");
            return None;
        }
        Some(Frame { w, h, stride, data, seq: 0 })
    }

    fn render_gl(&mut self, w: u32, h: u32) -> Option<Frame> {
        use glow::HasContext;
        let gl = self.gl.as_mut().unwrap();
        unsafe {
            if gl.size != (w, h) || gl.fbo.is_none() {
                if let Some(f) = gl.fbo.take() {
                    gl.glow.delete_framebuffer(f);
                }
                if let Some(t) = gl.tex.take() {
                    gl.glow.delete_texture(t);
                }
                let tex = gl.glow.create_texture().ok()?;
                gl.glow.bind_texture(glow::TEXTURE_2D, Some(tex));
                gl.glow.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, w as i32, h as i32);
                let fbo = gl.glow.create_framebuffer().ok()?;
                gl.glow.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                gl.glow.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
                gl.fbo = Some(fbo);
                gl.tex = Some(tex);
                gl.size = (w, h);
            }
            let mut fbo = OpenglFbo { fbo: gl.fbo.unwrap().0.get() as i32, w: w as i32, h: h as i32, internal_format: glow::RGBA8 as i32 };
            let mut flip: i32 = 0;
            let mut params = [
                mpv::param(mpv::PARAM_OPENGL_FBO, &mut fbo as *mut _ as *mut c_void),
                mpv::param(mpv::PARAM_FLIP_Y, &mut flip as *mut _ as *mut c_void),
                mpv::end(),
            ];
            if let Err(e) = self.rc.as_ref().unwrap().render(&mut params) {
                eprintln!("mpv gl render: {e}");
                return None;
            }
            let mut data = vec![0u8; (w * h * 4) as usize];
            gl.glow.bind_framebuffer(glow::READ_FRAMEBUFFER, gl.fbo);
            gl.glow.pixel_store_i32(glow::PACK_ALIGNMENT, 4);
            gl.glow.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut data)));
            Some(Frame { w, h, stride: w * 4, data, seq: 0 })
        }
    }
}

// ---- iced side --------------------------------------------------------------------------------

pub struct Program {
    pub tex: Arc<Tex>,
}

impl<Message> shader::Program<Message> for Program {
    type State = ();
    type Primitive = Primitive;

    fn draw(&self, _: &(), _: iced::mouse::Cursor, _: Rectangle) -> Primitive {
        Primitive { tex: self.tex.clone() }
    }
}

#[derive(Debug)]
pub struct Primitive {
    tex: Arc<Tex>,
}

pub struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    format: wgpu::TextureFormat,
    texture: Option<(wgpu::Texture, wgpu::BindGroup, u32, u32)>,
    seq: u64,
}

pub(crate) const SHADER: &str = r#"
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

/// The textured-quad pipeline both texture routes draw with.
pub(crate) fn quad_pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> (wgpu::RenderPipeline, wgpu::BindGroupLayout, wgpu::Sampler) {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("mpv"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("mpv"),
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
        label: Some("mpv"),
        bind_group_layouts: &[&layout],
        push_constant_ranges: &[],
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("mpv"),
        layout: Some(&pl),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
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
    (pipeline, layout, sampler)
}

pub(crate) fn bind(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, texture: &wgpu::Texture) -> wgpu::BindGroup {
    let view = texture.create_view(&Default::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("mpv"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    })
}

impl shader::Pipeline for Pipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let (pipeline, layout, sampler) = quad_pipeline(device, format);
        Pipeline { pipeline, layout, sampler, format, texture: None, seq: 0 }
    }
}

impl shader::Primitive for Primitive {
    type Pipeline = Pipeline;

    fn prepare(&self, p: &mut Pipeline, device: &wgpu::Device, queue: &wgpu::Queue, bounds: &Rectangle, viewport: &Viewport) {
        let scale = viewport.scale_factor() as f32;
        let w = (bounds.width * scale).round().max(1.0) as u32;
        let h = (bounds.height * scale).round().max(1.0) as u32;
        let Some(frame) = self.tex.frame_for(w, h) else { return };
        if (frame.w, frame.h) != (w, h) {
            self.tex.stats.stretched.fetch_add(1, Relaxed);
        }
        if frame.seq == p.seq {
            return;
        }
        p.seq = frame.seq;
        let fmt = if p.format.is_srgb() { wgpu::TextureFormat::Rgba8UnormSrgb } else { wgpu::TextureFormat::Rgba8Unorm };
        let reuse = matches!(&p.texture, Some((_, _, tw, th)) if *tw == frame.w && *th == frame.h);
        if !reuse {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("mpv frame"),
                size: wgpu::Extent3d { width: frame.w, height: frame.h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: fmt,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let bind = bind(device, &p.layout, &p.sampler, &texture);
            p.texture = Some((texture, bind, frame.w, frame.h));
        }
        let (texture, ..) = p.texture.as_ref().unwrap();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &frame.data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(frame.stride), rows_per_image: Some(frame.h) },
            wgpu::Extent3d { width: frame.w, height: frame.h, depth_or_array_layers: 1 },
        );
        self.tex.stats.frame_presented();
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
