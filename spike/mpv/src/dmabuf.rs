//! Route B proper (zero copy): mpv renders with OpenGL into textures that are dmabufs shared
//! with iced's Vulkan device, and iced samples them in its own frame. One surface, no copy.
//!
//! wgpu doesn't enable `VK_EXT_image_drm_format_modifier`, so the images are LINEAR: Vulkan
//! allocates them with exportable dmabuf memory (wgpu enables `VK_KHR_external_memory_fd` and
//! `VK_EXT_external_memory_dma_buf`), GL imports the fd through `EGL_EXT_image_dma_buf_import`
//! with Vulkan's row pitch. A pool of four per size: one shown, one ready, one being rendered, one
//! retired for a frame (iced's previous frame may still be sampling it). GL finishes
//! (`glFinish`) before a buffer is handed over: simple, and costs latency rather than copies.
//!
//! Needs a GPU (a render node for the surfaceless EGL context, and a Vulkan driver that exports
//! dmabufs): it does not run on lavapipe without /dev/udmabuf. Nothing here is synchronised the
//! way a product must be (no queue family ownership transfer, no sync_file fences).

use crate::gl::{self, Context};
use crate::mpv::{self, Mpv, OpenglFbo, OpenglInitParams, RenderContext};
use crate::stats::Stats;
use crate::tex;
use ash::vk;
use iced::Rectangle;
use iced::widget::shader::{self, Viewport};
use khronos_egl as egl;
use std::ffi::c_void;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const N: usize = 4;
const SYNC_TIMEOUT: Duration = Duration::from_millis(50);
const DRM_FORMAT_ABGR8888: u32 = 0x3432_4241;

struct Exported {
    fd: OwnedFd,
    pitch: u32,
    offset: u32,
}

enum Cmd {
    Update,
    Pool { generation: u64, w: u32, h: u32, bufs: Vec<Exported>, ack: SyncSender<()> },
    Quit,
}

#[derive(Default)]
struct Slots {
    generation: u64,
    front: Option<usize>,
    pending: Option<usize>,
    retired: Option<usize>,
}

pub struct Dmabuf {
    tx: Sender<Cmd>,
    slots: Mutex<Slots>,
    stats: Arc<Stats>,
    wake: Box<dyn Fn() + Send + Sync>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl std::fmt::Debug for Dmabuf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Dmabuf")
    }
}

impl Dmabuf {
    pub fn new(mpv: Arc<Mpv>, wl_display: *mut c_void, stats: Arc<Stats>, wake: impl Fn() + Send + Sync + 'static) -> anyhow::Result<Arc<Self>> {
        let (tx, rx) = mpsc::channel();
        let me = Arc::new(Dmabuf {
            tx: tx.clone(),
            slots: Mutex::new(Slots::default()),
            stats,
            wake: Box::new(wake),
            thread: Mutex::new(None),
        });
        let (init_tx, init_rx) = mpsc::sync_channel(1);
        let me2 = me.clone();
        let wl = wl_display as usize;
        let thread = std::thread::Builder::new().name("mpv-dmabuf".into()).spawn(move || {
            match Worker::new(mpv, wl as *mut c_void, me2, tx) {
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
        *me.thread.lock().unwrap() = Some(thread);
        Ok(me)
    }

    pub fn quit(&self) {
        let _ = self.tx.send(Cmd::Quit);
        if let Some(t) = self.thread.lock().unwrap().take() {
            let _ = t.join();
        }
    }
}

struct Buf {
    image: egl::Image,
    tex: glow::Texture,
    fbo: glow::Framebuffer,
}

struct Worker {
    ctx: Context,
    glow: glow::Context,
    image_target: unsafe extern "system" fn(u32, *const c_void),
    rc: Option<RenderContext>,
    _mpv: Arc<Mpv>,
    me: Arc<Dmabuf>,
    bufs: Vec<Buf>,
    generation: u64,
    size: (u32, u32),
}

impl Worker {
    fn new(mpv: Arc<Mpv>, wl_display: *mut c_void, me: Arc<Dmabuf>, tx: Sender<Cmd>) -> anyhow::Result<Self> {
        let ctx = Context::new(gl::PLATFORM_SURFACELESS_MESA, std::ptr::null_mut(), false)?;
        ctx.make_current(None)?;
        let glow = ctx.glow();
        *me.stats.renderer.lock().unwrap() = ctx.renderer_string(&glow);
        let f = ctx
            .egl
            .get_proc_address("glEGLImageTargetTexture2DOES")
            .ok_or_else(|| anyhow::anyhow!("no glEGLImageTargetTexture2DOES"))?;
        let image_target: unsafe extern "system" fn(u32, *const c_void) = unsafe { std::mem::transmute(f) };
        let mut init = OpenglInitParams { get_proc_address: Some(gl::get_proc_address), get_proc_address_ctx: std::ptr::null_mut() };
        let mut params = [
            mpv::param(mpv::PARAM_API_TYPE, mpv::API_OPENGL.as_ptr() as *mut c_void),
            mpv::param(mpv::PARAM_OPENGL_INIT_PARAMS, &mut init as *mut _ as *mut c_void),
            mpv::param(mpv::PARAM_WL_DISPLAY, wl_display),
            mpv::end(),
        ];
        let mut rc = unsafe { RenderContext::new(&mpv, &mut params) }?;
        rc.set_update_callback(move || {
            let _ = tx.send(Cmd::Update);
        });
        Ok(Worker { ctx, glow, image_target, rc: Some(rc), _mpv: mpv, me, bufs: vec![], generation: 0, size: (0, 0) })
    }

    fn run(&mut self, rx: Receiver<Cmd>) {
        while let Ok(cmd) = rx.recv() {
            match cmd {
                Cmd::Quit => break,
                Cmd::Update => {
                    let flags = self.rc.as_ref().unwrap().update();
                    if flags & mpv::UPDATE_FRAME != 0 && !self.bufs.is_empty() {
                        self.render();
                    }
                }
                Cmd::Pool { generation, w, h, bufs, ack } => {
                    if let Err(e) = self.import(generation, w, h, bufs) {
                        eprintln!("dmabuf import: {e:#}");
                    } else {
                        self.render();
                    }
                    let _ = ack.send(());
                }
            }
        }
        self.drop_bufs();
        self.rc = None;
        let _ = self.ctx.egl.make_current(self.ctx.display, None, None, None);
    }

    fn drop_bufs(&mut self) {
        use glow::HasContext;
        for b in self.bufs.drain(..) {
            unsafe {
                self.glow.delete_framebuffer(b.fbo);
                self.glow.delete_texture(b.tex);
            }
            let _ = self.ctx.egl.destroy_image(self.ctx.display, b.image);
        }
    }

    fn import(&mut self, generation: u64, w: u32, h: u32, exported: Vec<Exported>) -> anyhow::Result<()> {
        use glow::HasContext;
        self.drop_bufs();
        for e in exported {
            let attrs: [egl::Attrib; 17] = [
                egl::WIDTH as _,
                w as _,
                egl::HEIGHT as _,
                h as _,
                0x3271, // EGL_LINUX_DRM_FOURCC_EXT
                DRM_FORMAT_ABGR8888 as _,
                0x3272, // EGL_DMA_BUF_PLANE0_FD_EXT
                e.fd.as_raw_fd() as _,
                0x3273, // EGL_DMA_BUF_PLANE0_OFFSET_EXT
                e.offset as _,
                0x3274, // EGL_DMA_BUF_PLANE0_PITCH_EXT
                e.pitch as _,
                0x3443, // EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT (DRM_FORMAT_MOD_LINEAR = 0)
                0,
                0x3444, // EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT
                0,
                egl::ATTRIB_NONE,
            ];
            let image = self.ctx.egl.create_image(
                self.ctx.display,
                unsafe { egl::Context::from_ptr(egl::NO_CONTEXT) },
                0x3270, // EGL_LINUX_DMA_BUF_EXT
                unsafe { egl::ClientBuffer::from_ptr(std::ptr::null_mut()) },
                &attrs,
            )?;
            // EGL dup()s the fd; ours closes when `e` drops.
            unsafe {
                let tex = self.glow.create_texture().map_err(anyhow::Error::msg)?;
                self.glow.bind_texture(glow::TEXTURE_2D, Some(tex));
                (self.image_target)(glow::TEXTURE_2D, image.as_ptr());
                let fbo = self.glow.create_framebuffer().map_err(anyhow::Error::msg)?;
                self.glow.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                self.glow.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
                let status = self.glow.check_framebuffer_status(glow::FRAMEBUFFER);
                anyhow::ensure!(status == glow::FRAMEBUFFER_COMPLETE, "FBO incomplete: {status:#x}");
                self.bufs.push(Buf { image, tex, fbo });
            }
        }
        self.generation = generation;
        self.size = (w, h);
        Ok(())
    }

    fn render(&mut self) {
        use glow::HasContext;
        let t = Instant::now();
        let slot = {
            let s = self.me.slots.lock().unwrap();
            if s.generation != self.generation {
                return;
            }
            (0..self.bufs.len()).find(|i| Some(*i) != s.front && Some(*i) != s.pending && Some(*i) != s.retired)
        };
        let Some(slot) = slot else { return };
        let (w, h) = self.size;
        let mut fbo = OpenglFbo { fbo: self.bufs[slot].fbo.0.get() as i32, w: w as i32, h: h as i32, internal_format: glow::RGBA8 as i32 };
        let mut flip: i32 = 0;
        let mut params = [
            mpv::param(mpv::PARAM_OPENGL_FBO, &mut fbo as *mut _ as *mut c_void),
            mpv::param(mpv::PARAM_FLIP_Y, &mut flip as *mut _ as *mut c_void),
            mpv::end(),
        ];
        if let Err(e) = unsafe { self.rc.as_ref().unwrap().render(&mut params) } {
            eprintln!("mpv render: {e}");
            return;
        }
        unsafe { self.glow.finish() };
        {
            let mut s = self.me.slots.lock().unwrap();
            if s.generation == self.generation {
                s.pending = Some(slot);
            }
        }
        self.rc.as_ref().unwrap().report_swap();
        self.me.stats.render_us.lock().unwrap().push(t.elapsed().as_micros() as u64);
        (self.me.wake)();
    }
}

// ---- Vulkan side (iced thread) ----------------------------------------------------------------

fn export_pool(device: &wgpu::Device, w: u32, h: u32, srgb: bool) -> anyhow::Result<(Vec<wgpu::Texture>, Vec<Exported>)> {
    use wgpu::hal::api::Vulkan;
    let hal = unsafe { device.as_hal::<Vulkan>() }.ok_or_else(|| anyhow::anyhow!("not a Vulkan device"))?;
    let exts = hal.enabled_device_extensions();
    anyhow::ensure!(
        exts.contains(&ash::khr::external_memory_fd::NAME) && exts.contains(&ash::ext::external_memory_dma_buf::NAME),
        "wgpu's Vulkan device lacks VK_KHR_external_memory_fd / VK_EXT_external_memory_dma_buf"
    );
    let raw = hal.raw_device().clone();
    let instance = hal.shared_instance().raw_instance();
    let pd = hal.raw_physical_device();
    let fd_ext = ash::khr::external_memory_fd::Device::new(instance, &raw);
    let mem_props = unsafe { instance.get_physical_device_memory_properties(pd) };
    let format = if srgb { vk::Format::R8G8B8A8_SRGB } else { vk::Format::R8G8B8A8_UNORM };
    let mut out = vec![];
    let mut exported = vec![];
    for _ in 0..N {
        let mut ext_info = vk::ExternalMemoryImageCreateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D { width: w, height: h, depth: 1 })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::LINEAR)
            .usage(vk::ImageUsageFlags::SAMPLED)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .push_next(&mut ext_info);
        let image = unsafe { raw.create_image(&info, None) }?;
        let req = unsafe { raw.get_image_memory_requirements(image) };
        let idx = (0..mem_props.memory_type_count)
            .find(|i| {
                req.memory_type_bits & (1 << i) != 0
                    && mem_props.memory_types[*i as usize].property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
            })
            .or_else(|| (0..mem_props.memory_type_count).find(|i| req.memory_type_bits & (1 << i) != 0))
            .ok_or_else(|| anyhow::anyhow!("no memory type"))?;
        let mut export = vk::ExportMemoryAllocateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(req.size)
            .memory_type_index(idx)
            .push_next(&mut export)
            .push_next(&mut dedicated);
        let mem = unsafe { raw.allocate_memory(&alloc, None) }?;
        unsafe { raw.bind_image_memory(image, mem, 0) }?;
        let layout = unsafe {
            raw.get_image_subresource_layout(image, vk::ImageSubresource { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, array_layer: 0 })
        };
        let fd = unsafe {
            fd_ext.get_memory_fd(&vk::MemoryGetFdInfoKHR::default().memory(mem).handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT))
        }?;
        exported.push(Exported { fd: unsafe { OwnedFd::from_raw_fd(fd) }, pitch: layout.row_pitch as u32, offset: layout.offset as u32 });

        let wformat = if srgb { wgpu::TextureFormat::Rgba8UnormSrgb } else { wgpu::TextureFormat::Rgba8Unorm };
        let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let hal_desc = wgpu::hal::TextureDescriptor {
            label: Some("mpv dmabuf"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wformat,
            usage: wgpu::TextureUses::RESOURCE,
            memory_flags: wgpu::hal::MemoryFlags::empty(),
            view_formats: vec![],
        };
        let raw2 = raw.clone();
        let drop_cb: wgpu::hal::DropCallback = Box::new(move || unsafe {
            raw2.destroy_image(image, None);
            raw2.free_memory(mem, None);
        });
        let hal_tex = unsafe { hal.texture_from_raw(image, &hal_desc, Some(drop_cb)) };
        let texture = unsafe {
            device.create_texture_from_hal::<Vulkan>(
                hal_tex,
                &wgpu::TextureDescriptor {
                    label: Some("mpv dmabuf"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wformat,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
            )
        };
        out.push(texture);
    }
    drop(hal);
    Ok((out, exported))
}

pub struct Program {
    pub dmabuf: Arc<Dmabuf>,
}

impl<Message> shader::Program<Message> for Program {
    type State = ();
    type Primitive = Primitive;

    fn draw(&self, _: &(), _: iced::mouse::Cursor, _: Rectangle) -> Primitive {
        Primitive { dmabuf: self.dmabuf.clone() }
    }
}

#[derive(Debug)]
pub struct Primitive {
    dmabuf: Arc<Dmabuf>,
}

pub struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    format: wgpu::TextureFormat,
    pool: Vec<(wgpu::Texture, wgpu::BindGroup)>,
    size: (u32, u32),
    generation: u64,
    front: Option<usize>,
    failed: bool,
}

impl shader::Pipeline for Pipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let (pipeline, layout, sampler) = tex::quad_pipeline(device, format);
        Pipeline { pipeline, layout, sampler, format, pool: vec![], size: (0, 0), generation: 0, front: None, failed: false }
    }
}

impl shader::Primitive for Primitive {
    type Pipeline = Pipeline;

    fn prepare(&self, p: &mut Pipeline, device: &wgpu::Device, _queue: &wgpu::Queue, bounds: &Rectangle, viewport: &Viewport) {
        if p.failed {
            return;
        }
        let d = &self.dmabuf;
        let scale = viewport.scale_factor() as f32;
        let w = (bounds.width * scale).round().max(1.0) as u32;
        let h = (bounds.height * scale).round().max(1.0) as u32;
        if p.size != (w, h) {
            d.stats.geometry_changes.fetch_add(1, Relaxed);
            let t = Instant::now();
            match export_pool(device, w, h, p.format.is_srgb()) {
                Ok((bufs, exported)) => {
                    p.generation += 1;
                    {
                        let mut s = d.slots.lock().unwrap();
                        *s = Slots { generation: p.generation, ..Default::default() };
                    }
                    p.pool = bufs
                        .into_iter()
                        .map(|t| {
                            let bind = tex::bind(device, &p.layout, &p.sampler, &t);
                            (t, bind)
                        })
                        .collect();
                    p.size = (w, h);
                    p.front = None;
                    let (ack_tx, ack_rx) = mpsc::sync_channel(1);
                    if d.tx.send(Cmd::Pool { generation: p.generation, w, h, bufs: exported, ack: ack_tx }).is_ok()
                        && ack_rx.recv_timeout(SYNC_TIMEOUT).is_err()
                    {
                        d.stats.late.fetch_add(1, Relaxed);
                    }
                }
                Err(e) => {
                    eprintln!("dmabuf export failed: {e:#}");
                    p.failed = true;
                    return;
                }
            }
            d.stats.sync_wait_us.lock().unwrap().push(t.elapsed().as_micros() as u64);
        }
        let mut s = d.slots.lock().unwrap();
        if s.generation == p.generation {
            if let Some(next) = s.pending.take() {
                s.retired = s.front;
                s.front = Some(next);
                p.front = Some(next);
                d.stats.frame_presented();
            } else {
                // Nothing new this frame: what was retired a frame ago is free now.
                s.retired = None;
            }
        }
    }

    fn draw(&self, p: &Pipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        if let Some(i) = p.front {
            pass.set_pipeline(&p.pipeline);
            pass.set_bind_group(0, &p.pool[i].1, &[]);
            pass.draw(0..4, 0..1);
        }
        true
    }
}
