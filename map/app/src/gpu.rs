//! The canvas: one picture the size of the window, drawn by the graphics card in one pass.

use crate::{Point, text, thumbs, wgpu};
use bytemuck::{Pod, Zeroable};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
pub struct Boxy { pub at: [f32; 4], pub from: [f32; 4], pub fill: u32, pub line: u32, pub shape: [f32; 4], pub kind: u32 }
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
pub struct Curve { pub a: [f32; 3], pub b: [f32; 3], pub ink: u32 }

/// What one frame draws. Short and long curves are apart, since long ones need more pieces; quiet ones come
/// first, then branches with something happening, then the lit path.
#[derive(Default)]
pub struct Scene { pub curves: [[Vec<Curve>; 2]; 3], pub boxes: Vec<Boxy> }
impl Scene {
    pub fn clear(&mut self) { self.curves.iter_mut().flatten().for_each(Vec::clear); self.boxes.clear() }
}

const PIECES: [u32; 2] = [18, 64];

pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub canvas: wgpu::Texture,
    pub atlas: wgpu::Texture,
    pub small: wgpu::Texture,
    pub large: wgpu::Texture,
    view: wgpu::Buffer,
    group: wgpu::BindGroup,
    boxes: wgpu::RenderPipeline,
    curves: [wgpu::RenderPipeline; 2],
    box_buf: wgpu::Buffer,
    curve_buf: wgpu::Buffer,
    /// What the two buffers hold: runs of curves, and how many boxes.
    held: (Vec<(usize, std::ops::Range<u32>)>, u32),
}

pub struct Card { pub instance: wgpu::Instance, pub adapter: wgpu::Adapter, pub device: wgpu::Device, pub queue: wgpu::Queue }

/// Everything here answers at once on Windows, so there's nothing to wait for.
fn now<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    match f.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) { std::task::Poll::Ready(v) => v, _ => panic!("the graphics card didn't answer") }
}

impl Card {
    /// Decision: the window is handed to Windows as a DirectComposition picture, so Windows puts it on the screen with
    /// everything else. That should keep the screen at its own steady rate, which only a real screen can show. As a plain
    /// window in front, G-SYNC switched on and the screen followed its frames: it draws only when something changes, so
    /// the refresh went between 41 and 240 a second (measured 28 December 2026). An OLED's dark greys can change with that.
    /// PC_MAP_SHOW=window or PC_MAP_SHOW=vulkan shows it the old ways, to compare.
    pub fn open() -> Card {
        let how = std::env::var("PC_MAP_SHOW").unwrap_or_default();
        if how == "vulkan" && let Some(card) = Self::try_open(wgpu::Backends::VULKAN, None, false) { return card }
        // Microsoft's newer shader compiler, put beside the program by install.ps1, takes about 350 ms off the first
        // frame. Windows' own is slow but always there. Only this one place is looked in, never the PATH.
        let new = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("dxcompiler.dll"))).filter(|p| p.is_file()).map(|p| wgpu::Dx12Compiler::DynamicDxc { dxc_path: p.to_string_lossy().into_owned() });
        // Vulkan can't be composed on purpose, so it's only for a PC without DX12.
        new.and_then(|c| Self::try_open(wgpu::Backends::DX12, Some(c), how != "window"))
            .or_else(|| Self::try_open(wgpu::Backends::DX12, Some(wgpu::Dx12Compiler::Fxc), how != "window"))
            .or_else(|| Self::try_open(wgpu::Backends::VULKAN, None, false)).unwrap_or_else(|| {
                // A picture or test must never open a dialog on a user's desktop.
                if !cfg!(test) && std::env::args().nth(1).is_none_or(|arg| matches!(arg.as_str(), "--map" | "--library" | "--roadmap" | "--calendar")) {
                    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
                    // SAFETY: both strings are null-terminated constants.
                    unsafe { let _ = MessageBoxW(None, windows::core::w!("Map needs DirectX 12 or Vulkan. Check the display driver and try again."), windows::core::w!("Rocker Map"), MB_ICONERROR | MB_OK); }
                }
                panic!("No supported DirectX 12 or Vulkan adapter");
            })
    }

    /// Windows' own software renderer, for a test that needs a map and draws nothing. It leaves the graphics card alone.
    #[cfg(test)]
    pub fn software() -> Card {
        let mut d = wgpu::InstanceDescriptor::new_without_display_handle();
        d.backends = wgpu::Backends::DX12;
        d.flags = wgpu::InstanceFlags::empty();
        let instance = wgpu::Instance::new(d);
        let adapter = now(instance.request_adapter(&wgpu::RequestAdapterOptions { force_fallback_adapter: true, ..Default::default() })).unwrap();
        assert_eq!(adapter.get_info().device_type, wgpu::DeviceType::Cpu);
        let (device, queue) = now(adapter.request_device(&wgpu::DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() })).unwrap();
        Card { instance, adapter, device, queue }
    }

    fn try_open(backend: wgpu::Backends, compiler: Option<wgpu::Dx12Compiler>, composed: bool) -> Option<Card> {
        let mut d = wgpu::InstanceDescriptor::new_without_display_handle();
        d.backends = backend;
        d.flags = wgpu::InstanceFlags::empty();
        if let Some(c) = compiler { d.backend_options.dx12.shader_compiler = c }
        if composed { d.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual }
        let instance = wgpu::Instance::new(d);
        crate::pc::step("instance");
        let adapter = now(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).ok()?;
        if backend == wgpu::Backends::VULKAN && adapter.get_info().device_type == wgpu::DeviceType::Cpu { return None }
        crate::pc::step("adapter");
        let (device, queue) = now(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some(crate::NAME),
            required_features: wgpu::Features::empty(),
            required_limits: adapter.limits(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        })).ok()?;
        crate::pc::step("device");
        Some(Card { instance, adapter, device, queue })
    }
}

impl Gpu {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, size: (u32, u32)) -> Gpu {
        use wgpu::TextureUsages as U;
        let tex = |label, (w, h, n): (u32, u32, u32), mips, format, usage| device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label), size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: n }, mip_level_count: mips, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage, view_formats: &[],
        });
        let rgba = wgpu::TextureFormat::Rgba8Unorm;
        let canvas = tex("canvas", (size.0, size.1, 1), 1, rgba, U::TEXTURE_BINDING | U::RENDER_ATTACHMENT | U::COPY_SRC);
        let atlas = tex("letters", (text::ATLAS, text::ATLAS, text::LAYERS), 1, wgpu::TextureFormat::R8Unorm, U::TEXTURE_BINDING | U::COPY_DST);
        let small = tex("small thumbnails", thumbs::SMALL, 1, rgba, U::TEXTURE_BINDING | U::COPY_DST);
        let large = tex("large thumbnails", thumbs::LARGE, thumbs::MIPS, rgba, U::TEXTURE_BINDING | U::COPY_DST);
        crate::pc::step("textures");
        let buf = |label, size, usage| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false });
        use wgpu::BufferUsages as B;
        let view = buf("view", 32, B::UNIFORM | B::COPY_DST);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(include_str!("draw.wgsl").into()) });
        let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let picture = |binding| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2Array, multisampled: false }, count: None };
        let shape = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[
            wgpu::BindGroupLayoutEntry { binding: 0, visibility: both, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
            picture(1), picture(2), picture(3),
            wgpu::BindGroupLayoutEntry { binding: 4, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
        ] });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, mipmap_filter: wgpu::MipmapFilterMode::Linear, ..Default::default() });
        let stack = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        let (va, vs, vl) = (stack(&atlas), stack(&small), stack(&large));
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &shape, entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: view.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&va) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&vs) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&vl) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&sampler) },
        ] });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&shape)], immediate_size: 0 });
        let pipe = |v, f, stride, attributes: &[wgpu::VertexAttribute], constants: &[(&str, f64)]| device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(v), layout: Some(&layout),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some(v), compilation_options: wgpu::PipelineCompilationOptions { constants, ..Default::default() }, buffers: &[Some(wgpu::VertexBufferLayout { array_stride: stride, step_mode: wgpu::VertexStepMode::Instance, attributes })] },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None, multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &shader, entry_point: Some(f), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: rgba, blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })] }),
            multiview_mask: None, cache: None,
        });
        let boxes = pipe("box_v", "box_f", size_of::<Boxy>() as u64, &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Unorm8x4, 3 => Unorm8x4, 4 => Float32x4, 5 => Uint32], &[]);
        let curves = PIECES.map(|n| pipe("curve_v", "curve_f", size_of::<Curve>() as u64, &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Unorm8x4], &[("PIECES", n as f64)]));
        crate::pc::step("map's shaders");
        Gpu {
            box_buf: buf("boxes", 4096 * size_of::<Boxy>() as u64, B::VERTEX | B::COPY_DST),
            curve_buf: buf("curves", 1024 * size_of::<Curve>() as u64, B::VERTEX | B::COPY_DST),
            held: (vec![], 0), device: device.clone(), queue: queue.clone(), canvas, atlas, small, large, view, group, boxes, curves,
        }
    }

    /// The window changed size.
    pub fn resize(&mut self, size: (u32, u32)) {
        use wgpu::TextureUsages as U;
        self.canvas = self.device.create_texture(&wgpu::TextureDescriptor { label: Some("canvas"), size: wgpu::Extent3d { width: size.0.max(1), height: size.1.max(1), depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: U::TEXTURE_BINDING | U::RENDER_ATTACHMENT | U::COPY_SRC, view_formats: &[] });
    }

    /// Draws a new picture, or with None the last one again. `slide` moves it by that many pixels.
    pub fn draw(&mut self, s: Option<&Scene>, slide: Point, light: bool) {
        let q = &self.queue;
        let size = self.canvas.size();
        q.write_buffer(&self.view, 0, bytemuck::cast_slice(&[size.width as f32, size.height as f32, text::ATLAS as f32, 0., slide.x, slide.y, 0., 0.]));
        if let Some(s) = s {
            // Room for whatever there is, and a bit more, so it doesn't grow again on the next frame.
            let grown = |b: &wgpu::Buffer, need: usize| (b.size() < need as u64).then(|| self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (need as u64 * 3 / 2).next_multiple_of(4), usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }));
            if let Some(b) = grown(&self.box_buf, s.boxes.len() * size_of::<Boxy>()) { self.box_buf = b }
            if let Some(b) = grown(&self.curve_buf, s.curves.iter().flatten().map(Vec::len).sum::<usize>() * size_of::<Curve>()) { self.curve_buf = b }
            q.write_buffer(&self.box_buf, 0, bytemuck::cast_slice(&s.boxes));
            self.held = (vec![], s.boxes.len() as u32);
            let mut at = 0u32;
            for (i, c) in s.curves.iter().flat_map(|p| p.iter().enumerate()) {
                if c.is_empty() { continue }
                q.write_buffer(&self.curve_buf, at as u64 * size_of::<Curve>() as u64, bytemuck::cast_slice(c));
                self.held.0.push((i, at..at + c.len() as u32));
                at += c.len() as u32;
            }
        }
        let mut e = self.device.create_command_encoder(&Default::default());
        {
            let bg = crate::look::rgb(crate::look::colour(light, crate::look::BG)).map(|v| v as f64 / 255.);
            let view = self.canvas.create_view(&Default::default());
            let mut p = e.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("canvas"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: bg[0], g: bg[1], b: bg[2], a: 1. }), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None, multiview_mask: None,
            });
            p.set_bind_group(0, &self.group, &[]);
            p.set_vertex_buffer(0, self.curve_buf.slice(..));
            for (i, r) in &self.held.0 { p.set_pipeline(&self.curves[*i]); p.draw(0..(PIECES[*i] + 2) * 2, r.clone()) }
            p.set_pipeline(&self.boxes);
            p.set_vertex_buffer(0, self.box_buf.slice(..));
            p.draw(0..4, 0..self.held.1);
        }
        q.submit([e.finish()]);
    }

    pub fn finish(&self) { self.device.poll(wgpu::PollType::wait_indefinitely()).unwrap(); }

    pub fn pixels(&self, t: &wgpu::Texture) -> Vec<u8> {
        let (w, h) = (t.width(), t.height());
        let row = (w * 4).next_multiple_of(256);
        let b = self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (row * h) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut e = self.device.create_command_encoder(&Default::default());
        e.copy_texture_to_buffer(t.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &b, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None } }, t.size());
        self.queue.submit([e.finish()]);
        b.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        self.finish();
        let d = b.slice(..).get_mapped_range().unwrap();
        d.chunks(row as usize).flat_map(|r| r[..w as usize * 4].iter().copied()).collect()
    }

    pub fn save(&self, t: &wgpu::Texture, path: &std::path::Path) {
        let (px, w, h) = (self.pixels(t), t.width(), t.height());
        let mut p = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path).unwrap()), w, h);
        p.set_color(png::ColorType::Rgba);
        p.set_depth(png::BitDepth::Eight);
        p.write_header().unwrap().write_image_data(&px).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::{Card, wgpu};
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW};
    use windows::core::w;

    /// Only a DirectComposition surface can blend with what's behind it, and no plain window's can. If this fails,
    /// the map is a plain window again, which is what set G-SYNC off. It can't see G-SYNC itself.
    #[test]
    fn windows_puts_the_map_on_the_screen() {
        let card = Card::open();
        assert_eq!(card.adapter.get_info().backend, wgpu::Backend::Dx12);
        // SAFETY: a window that's never shown, gone again before the test ends. The surface goes first.
        unsafe {
            let h = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("never shown"), WS_OVERLAPPEDWINDOW, 0, 0, 320, 200, None, None, None, None).unwrap();
            let window = wgpu::rwh::Win32WindowHandle::new(std::num::NonZeroIsize::new(h.0 as isize).unwrap());
            let surface = card.instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle { raw_display_handle: Some(wgpu::rwh::RawDisplayHandle::Windows(wgpu::rwh::WindowsDisplayHandle::new())), raw_window_handle: wgpu::rwh::RawWindowHandle::Win32(window) }).unwrap();
            let can = surface.get_capabilities(&card.adapter);
            drop(surface);
            DestroyWindow(h).unwrap();
            assert!(can.alpha_modes.contains(&wgpu::CompositeAlphaMode::PreMultiplied), "a plain window: {:?}", can.alpha_modes);
            // Slint asks for steady frames, and takes this one, which can tear, wherever it's offered.
            assert!(!can.present_modes.contains(&wgpu::PresentMode::FifoRelaxed));
        }
    }
}
