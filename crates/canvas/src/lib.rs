//! The ink layer behind andygauge.github.io: a stable-fluids simulation on WebGPU.
//!
//! `js/paint.js` creates a [`Painter`] for the `#paint` canvas, forwards pointer,
//! scroll, and resize events, and calls [`Painter::frame`] from
//! `requestAnimationFrame`. Everything else, from splats to the display, happens here.

use std::f32::consts::TAU;

use bytemuck::{Pod, Zeroable};
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;

/// Short side of the velocity/pressure grid, in cells.
const SIM_RES: u32 = 128;
/// Short side of the dye texture, in texels (capped by the canvas size).
const DYE_RES: u32 = 720;
const PRESSURE_ITERATIONS: usize = 20;
const PRESSURE_KEEP: f32 = 0.8;
const VELOCITY_DISSIPATION: f32 = 0.25;
const DYE_DISSIPATION: f32 = 0.35;
const CURL: f32 = 12.0;
/// How fast the matrix reveal (dye alpha) fades, per second.
const REVEAL_FADE: f32 = 1.4;
/// Matrix glyph cell, in CSS pixels.
const MATRIX_CELL: f32 = 18.0;
/// Pointer motion (uv per event) to velocity (sim texels per second).
const SPLAT_FORCE: f32 = 5200.0;
const SPLAT_RADIUS: f32 = 0.0022;
/// Seconds between unprompted drops while nobody is interacting.
const AMBIENT_EVERY: f32 = 2.2;
/// Uniform slots per frame; extra splats beyond this wait for the next frame.
const MAX_SLOTS: usize = 96;

const FIELD_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Params {
    texel: [f32; 2],
    dt: f32,
    dissipation: f32,
    point: [f32; 2],
    radius: f32,
    aspect: f32,
    color: [f32; 4],
    curl: f32,
    dark: f32,
    time: f32,
    strength: f32,
    res: [f32; 2],
    fade: f32,
    cell: f32,
}

struct Field {
    view: wgpu::TextureView,
}

impl Field {
    fn new(device: &wgpu::Device, label: &str, (width, height): (u32, u32)) -> Field {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FIELD_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        Field { view: texture.create_view(&Default::default()) }
    }
}

/// Two textures that take turns being read and written.
struct PingPong {
    read: Field,
    write: Field,
}

impl PingPong {
    fn new(device: &wgpu::Device, label: &str, size: (u32, u32)) -> PingPong {
        PingPong { read: Field::new(device, label, size), write: Field::new(device, label, size) }
    }

    fn swap(&mut self) {
        std::mem::swap(&mut self.read, &mut self.write);
    }
}

struct Fields {
    sim: (u32, u32),
    dye_size: (u32, u32),
    velocity: PingPong,
    dye: PingPong,
    pressure: PingPong,
    divergence: Field,
    curl: Field,
}

impl Fields {
    fn new(device: &wgpu::Device, width: u32, height: u32) -> Fields {
        let sim = grid(SIM_RES, width, height);
        let dye_size = grid(DYE_RES.min(width.min(height).max(1)), width, height);
        Fields {
            sim,
            dye_size,
            velocity: PingPong::new(device, "velocity", sim),
            dye: PingPong::new(device, "dye", dye_size),
            pressure: PingPong::new(device, "pressure", sim),
            divergence: Field::new(device, "divergence", sim),
            curl: Field::new(device, "curl", sim),
        }
    }
}

/// A grid whose short side is `short` cells and whose aspect matches the screen.
fn grid(short: u32, width: u32, height: u32) -> (u32, u32) {
    let aspect = width.max(1) as f32 / height.max(1) as f32;
    if aspect >= 1.0 {
        ((short as f32 * aspect).round() as u32, short)
    } else {
        (short, (short as f32 / aspect).round() as u32)
    }
}

struct Pipelines {
    curl: wgpu::RenderPipeline,
    vorticity: wgpu::RenderPipeline,
    divergence: wgpu::RenderPipeline,
    decay: wgpu::RenderPipeline,
    pressure: wgpu::RenderPipeline,
    gradient: wgpu::RenderPipeline,
    advect: wgpu::RenderPipeline,
    splat: wgpu::RenderPipeline,
    copy: wgpu::RenderPipeline,
    display: wgpu::RenderPipeline,
}

#[derive(Clone, Copy)]
enum Splat {
    /// Push the fluid and add to the dye: ink in rgb, matrix reveal in a.
    Ink { x: f32, y: f32, dx: f32, dy: f32, color: [f32; 4], radius: f32 },
    /// Push only (scrolling).
    Push { x: f32, y: f32, dx: f32, dy: f32, radius: f32 },
}

/// Ink colours from the site palette: purple, blue, green, pink, amber.
const PALETTE: [[f32; 3]; 5] = [
    [0.388, 0.392, 1.000],
    [0.035, 0.412, 0.855],
    [0.102, 0.498, 0.216],
    [0.749, 0.224, 0.537],
    [0.749, 0.529, 0.000],
];

#[wasm_bindgen]
pub struct Painter {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniforms: wgpu::Buffer,
    slot: u64,
    pipelines: Pipelines,
    fields: Fields,

    splats: Vec<Splat>,
    pointer: Option<(f32, f32)>,
    hue: f32,
    dark: bool,
    dpr: f32,
    time: f32,
    last_ms: Option<f64>,
    quiet_for: f32,
    seed: u32,
}

/// Create a painter for `canvas`, or fail if this browser has no usable WebGPU adapter.
#[wasm_bindgen]
pub async fn start(canvas: HtmlCanvasElement, dark: bool, dpr: f32) -> Result<Painter, JsValue> {
    console_error_panic_hook::set_once();
    let err = |e: &dyn std::fmt::Display| JsValue::from_str(&e.to_string());

    let (width, height) = (canvas.width().max(1), canvas.height().max(1));
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::BROWSER_WEBGPU,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let surface = instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas)).map_err(|e| err(&e))?;
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            ..Default::default()
        })
        .await
        .map_err(|e| err(&e))?;
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("paint"),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        })
        .await
        .map_err(|e| err(&e))?;

    let caps = surface.get_capabilities(&adapter);
    let format = caps.formats.iter().copied().find(|f| !f.is_srgb()).unwrap_or(caps.formats[0]);
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width,
        height,
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: wgpu::CompositeAlphaMode::Opaque,
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
        color_space: wgpu::SurfaceColorSpace::Auto,
    };
    surface.configure(&device, &config);

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("fluid"),
        source: wgpu::ShaderSource::Wgsl(include_str!("fluid.wgsl").into()),
    });

    let texture = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("pass"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(size_of::<Params>() as u64),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            texture(2),
            texture(3),
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("pass"),
        bind_group_layouts: &[Some(&layout)],
        ..Default::default()
    });
    let pipeline = |entry: &str, format: wgpu::TextureFormat| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(entry),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(entry),
                targets: &[Some(format.into())],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        })
    };
    let pipelines = Pipelines {
        curl: pipeline("fs_curl", FIELD_FORMAT),
        vorticity: pipeline("fs_vorticity", FIELD_FORMAT),
        divergence: pipeline("fs_divergence", FIELD_FORMAT),
        decay: pipeline("fs_decay", FIELD_FORMAT),
        pressure: pipeline("fs_pressure", FIELD_FORMAT),
        gradient: pipeline("fs_gradient", FIELD_FORMAT),
        advect: pipeline("fs_advect", FIELD_FORMAT),
        splat: pipeline("fs_splat", FIELD_FORMAT),
        copy: pipeline("fs_copy", FIELD_FORMAT),
        display: pipeline("fs_display", format),
    };

    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("linear"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let align = device.limits().min_uniform_buffer_offset_alignment as u64;
    let slot = (size_of::<Params>() as u64).div_ceil(align) * align;
    let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("params"),
        size: slot * MAX_SLOTS as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    let fields = Fields::new(&device, width, height);
    Ok(Painter {
        device,
        queue,
        surface,
        config,
        layout,
        sampler,
        uniforms,
        slot,
        pipelines,
        fields,
        splats: Vec::new(),
        pointer: None,
        hue: (js_sys::Math::random() * PALETTE.len() as f64) as f32,
        dark,
        dpr,
        time: 0.0,
        last_ms: None,
        quiet_for: AMBIENT_EVERY,
        seed: (js_sys::Math::random() * u32::MAX as f64) as u32 | 1,
    })
}

#[wasm_bindgen]
impl Painter {
    /// The canvas backing store changed size (CSS pixels times `dpr`). Ink and
    /// motion carry over into the resized grids.
    pub fn resize(&mut self, width: u32, height: u32, dpr: f32) {
        self.dpr = dpr;
        let (width, height) = (width.max(1), height.max(1));
        if (width, height) == (self.config.width, self.config.height) {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        let sim = grid(SIM_RES, width, height);
        let dye_size = grid(DYE_RES.min(width.min(height)), width, height);
        if (sim, dye_size) == (self.fields.sim, self.fields.dye_size) {
            return;
        }
        let old = std::mem::replace(&mut self.fields, Fields::new(&self.device, width, height));
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let mut slots = Vec::new();
        let copy = Params::default();
        let f = &self.fields;
        self.draw(&mut encoder, &mut slots, &self.pipelines.copy, copy, &old.velocity.read.view, &old.velocity.read.view, &f.velocity.read.view);
        self.draw(&mut encoder, &mut slots, &self.pipelines.copy, copy, &old.dye.read.view, &old.dye.read.view, &f.dye.read.view);
        self.submit(encoder, &slots);
    }

    pub fn set_dark(&mut self, dark: bool) {
        self.dark = dark;
    }

    /// Pointer at `(x, y)` in CSS pixels; moving it stirs the fluid and peels
    /// back the paper to show the matrix, which fades again behind it.
    pub fn pointer_move(&mut self, x: f32, y: f32, width: f32, height: f32) {
        let (u, v) = (x / width, y / height);
        if let Some((pu, pv)) = self.pointer.replace((u, v)) {
            let (dx, dy) = (u - pu, v - pv);
            if dx.abs() + dy.abs() > 1e-5 {
                self.hue = (self.hue + (dx.abs() + dy.abs()) * 2.5) % PALETTE.len() as f32;
                let [r, g, b, _] = self.ink(0.012);
                let reveal = (0.18 + (dx.abs() + dy.abs()) * 12.0).min(0.6);
                self.splats.push(Splat::Ink {
                    x: u,
                    y: v,
                    dx: dx * SPLAT_FORCE,
                    dy: dy * SPLAT_FORCE,
                    color: [r, g, b, reveal],
                    radius: SPLAT_RADIUS * 1.6,
                });
                self.quiet_for = 0.0;
            }
        }
    }

    pub fn pointer_leave(&mut self) {
        self.pointer = None;
    }

    /// A burst of ink at `(x, y)`: clicks, typed lines, the hero on load.
    pub fn drop_ink(&mut self, x: f32, y: f32, width: f32, height: f32, amount: f32) {
        let (u, v) = (x / width, y / height);
        let petals = 3 + (amount * 3.0) as usize;
        let start = self.random() * TAU;
        for i in 0..petals {
            let angle = start + TAU * i as f32 / petals as f32;
            let force = 180.0 * amount * (0.6 + 0.8 * self.random());
            self.hue = (self.hue + 0.35) % PALETTE.len() as f32;
            let color = self.ink(0.16 * amount);
            self.splats.push(Splat::Ink {
                x: u,
                y: v,
                dx: angle.cos() * force,
                dy: angle.sin() * force,
                color,
                radius: SPLAT_RADIUS * (0.8 + amount),
            });
        }
    }

    /// A bead of ink at `(x, y)` that runs downward: the hero terminal drips
    /// one from under its cursor for each typed line.
    pub fn drip(&mut self, x: f32, y: f32, width: f32, height: f32, amount: f32) {
        let (u, v) = (x / width, y / height);
        self.hue = (self.hue + 0.35) % PALETTE.len() as f32;
        let color = self.ink(0.22 * amount);
        let sway = (self.random() - 0.5) * 60.0;
        self.splats.push(Splat::Ink { x: u, y: v, dx: sway, dy: 420.0 * amount, color, radius: SPLAT_RADIUS * 1.4 });
        // A trailing push keeps the bead moving after it leaves the edge.
        self.splats.push(Splat::Push { x: u, y: v + 0.02, dx: 0.0, dy: 260.0 * amount, radius: SPLAT_RADIUS * 2.0 });
        self.quiet_for = 0.0;
    }

    /// The page scrolled by `dy` CSS pixels; the ink drifts with the content.
    pub fn scroll(&mut self, dy: f32, height: f32) {
        let push = (-dy / height * 2400.0).clamp(-900.0, 900.0);
        for _ in 0..2 {
            let x = self.random();
            let y = 0.2 + 0.6 * self.random();
            self.splats.push(Splat::Push { x, y, dx: 0.0, dy: push, radius: SPLAT_RADIUS * 18.0 });
        }
        self.quiet_for = self.quiet_for.min(AMBIENT_EVERY * 0.5);
    }

    /// Advance the simulation to `now_ms` (from `requestAnimationFrame`) and draw.
    pub fn frame(&mut self, now_ms: f64) {
        let dt = match self.last_ms.replace(now_ms) {
            Some(last) if now_ms > last => (((now_ms - last) / 1000.0) as f32).min(1.0 / 30.0),
            _ => 1.0 / 60.0,
        };
        self.time += dt;
        self.quiet_for += dt;
        if self.quiet_for > AMBIENT_EVERY {
            self.quiet_for = 0.0;
            self.ambient();
        }

        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            _ => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
        };
        let target = frame.texture.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let mut slots: Vec<Params> = Vec::with_capacity(MAX_SLOTS);

        let (sw, sh) = self.fields.sim;
        let texel = [1.0 / sw as f32, 1.0 / sh as f32];
        let aspect = self.config.width as f32 / self.config.height as f32;
        let base = Params { texel, dt, aspect, ..Default::default() };

        // Leave room for the fixed passes after the splats.
        let room = MAX_SLOTS - PRESSURE_ITERATIONS - 8;
        let take = self.splats.len().min(room / 2);
        let splats: Vec<Splat> = self.splats.drain(..take).collect();
        for splat in splats {
            let (x, y, dx, dy, radius, color) = match splat {
                Splat::Ink { x, y, dx, dy, color, radius } => (x, y, dx, dy, radius, Some(color)),
                Splat::Push { x, y, dx, dy, radius } => (x, y, dx, dy, radius, None),
            };
            let radius = if aspect > 1.0 { radius * aspect } else { radius };
            let push = Params { point: [x, y], radius, color: [dx, dy, 0.0, 0.0], ..base };
            self.pass(&mut encoder, &mut slots, Pass::Splat, push, Src::Velocity, Src::Velocity, Dst::Velocity);
            if let Some(color) = color {
                let ink = Params { point: [x, y], radius, color, ..base };
                self.pass(&mut encoder, &mut slots, Pass::Splat, ink, Src::Dye, Src::Dye, Dst::Dye);
            }
        }

        let curl = Params { curl: CURL, ..base };
        self.pass(&mut encoder, &mut slots, Pass::Curl, base, Src::Velocity, Src::Velocity, Dst::Curl);
        self.pass(&mut encoder, &mut slots, Pass::Vorticity, curl, Src::Velocity, Src::Curl, Dst::Velocity);
        self.pass(&mut encoder, &mut slots, Pass::Divergence, base, Src::Velocity, Src::Velocity, Dst::Divergence);
        let keep = Params { dissipation: PRESSURE_KEEP, ..base };
        self.pass(&mut encoder, &mut slots, Pass::Decay, keep, Src::Pressure, Src::Pressure, Dst::Pressure);
        for _ in 0..PRESSURE_ITERATIONS {
            self.pass(&mut encoder, &mut slots, Pass::Pressure, base, Src::Pressure, Src::Divergence, Dst::Pressure);
        }
        self.pass(&mut encoder, &mut slots, Pass::Gradient, base, Src::Pressure, Src::Velocity, Dst::Velocity);
        let carry_velocity = Params { dissipation: VELOCITY_DISSIPATION, fade: VELOCITY_DISSIPATION, ..base };
        self.pass(&mut encoder, &mut slots, Pass::Advect, carry_velocity, Src::Velocity, Src::Velocity, Dst::Velocity);
        let carry_dye = Params { dissipation: DYE_DISSIPATION, fade: REVEAL_FADE, ..base };
        self.pass(&mut encoder, &mut slots, Pass::Advect, carry_dye, Src::Velocity, Src::Dye, Dst::Dye);

        let (dw, dh) = self.fields.dye_size;
        let show = Params {
            texel: [1.0 / dw as f32, 1.0 / dh as f32],
            dark: if self.dark { 1.0 } else { 0.0 },
            time: self.time,
            strength: if self.dark { 0.8 } else { 0.55 },
            res: [self.config.width as f32, self.config.height as f32],
            cell: MATRIX_CELL * self.dpr,
            ..base
        };
        self.draw(&mut encoder, &mut slots, &self.pipelines.display, show, &self.fields.dye.read.view, &self.fields.dye.read.view, &target);

        self.submit(encoder, &slots);
        self.queue.present(frame);
    }
}

#[derive(Clone, Copy)]
enum Pass {
    Curl,
    Vorticity,
    Divergence,
    Decay,
    Pressure,
    Gradient,
    Advect,
    Splat,
}

#[derive(Clone, Copy)]
enum Src {
    Velocity,
    Dye,
    Pressure,
    Divergence,
    Curl,
}

#[derive(Clone, Copy)]
enum Dst {
    Velocity,
    Dye,
    Pressure,
    Divergence,
    Curl,
}

impl Painter {
    /// Upload this batch's uniforms (written before the commands run) and submit.
    fn submit(&self, encoder: wgpu::CommandEncoder, slots: &[Params]) {
        let mut bytes = vec![0u8; self.slot as usize * slots.len()];
        for (i, params) in slots.iter().enumerate() {
            let at = i * self.slot as usize;
            bytes[at..at + size_of::<Params>()].copy_from_slice(bytemuck::bytes_of(params));
        }
        self.queue.write_buffer(&self.uniforms, 0, &bytes);
        self.queue.submit([encoder.finish()]);
    }

    fn source(&self, src: Src) -> &wgpu::TextureView {
        let f = &self.fields;
        match src {
            Src::Velocity => &f.velocity.read.view,
            Src::Dye => &f.dye.read.view,
            Src::Pressure => &f.pressure.read.view,
            Src::Divergence => &f.divergence.view,
            Src::Curl => &f.curl.view,
        }
    }

    /// Run one simulation pass, then flip the ping-pong pair it wrote.
    #[allow(clippy::too_many_arguments)]
    fn pass(&mut self, encoder: &mut wgpu::CommandEncoder, slots: &mut Vec<Params>, pass: Pass, params: Params, a: Src, b: Src, dst: Dst) {
        let p = &self.pipelines;
        let pipeline = match pass {
            Pass::Curl => &p.curl,
            Pass::Vorticity => &p.vorticity,
            Pass::Divergence => &p.divergence,
            Pass::Decay => &p.decay,
            Pass::Pressure => &p.pressure,
            Pass::Gradient => &p.gradient,
            Pass::Advect => &p.advect,
            Pass::Splat => &p.splat,
        };
        let f = &self.fields;
        let target = match dst {
            Dst::Velocity => &f.velocity.write.view,
            Dst::Dye => &f.dye.write.view,
            Dst::Pressure => &f.pressure.write.view,
            Dst::Divergence => &f.divergence.view,
            Dst::Curl => &f.curl.view,
        };
        self.draw(encoder, slots, pipeline, params, self.source(a), self.source(b), target);
        match dst {
            Dst::Velocity => self.fields.velocity.swap(),
            Dst::Dye => self.fields.dye.swap(),
            Dst::Pressure => self.fields.pressure.swap(),
            Dst::Divergence | Dst::Curl => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        slots: &mut Vec<Params>,
        pipeline: &wgpu::RenderPipeline,
        params: Params,
        a: &wgpu::TextureView,
        b: &wgpu::TextureView,
        target: &wgpu::TextureView,
    ) {
        let offset = (slots.len() as u64 * self.slot) as u32;
        slots.push(params);
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.uniforms,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<Params>() as u64),
                    }),
                },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(a) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(b) },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind_group, &[offset]);
        pass.draw(0..3, 0..1);
    }

    /// Splat colour for the current hue. Light mode stores pigment absorbance
    /// (so the paper shows the ink colour); dark mode stores emitted light.
    fn ink(&self, amount: f32) -> [f32; 4] {
        let i = self.hue.floor() as usize % PALETTE.len();
        let j = (i + 1) % PALETTE.len();
        let t = self.hue.fract();
        let mix = |k: usize| PALETTE[i][k] * (1.0 - t) + PALETTE[j][k] * t;
        let rgb = [mix(0), mix(1), mix(2)];
        let [r, g, b] = if self.dark {
            rgb.map(|c| c * amount * 1.6)
        } else {
            let absorb = rgb.map(|c| -(c + 0.06).ln());
            let peak = absorb.iter().copied().fold(f32::EPSILON, f32::max);
            absorb.map(|a| a / peak * amount)
        };
        [r, g, b, 0.0]
    }

    /// A slow drop somewhere along the edges when nothing else is happening.
    fn ambient(&mut self) {
        let x = if self.random() < 0.5 { 0.05 + 0.2 * self.random() } else { 0.75 + 0.2 * self.random() };
        let y = 0.15 + 0.7 * self.random();
        let angle = self.random() * TAU;
        let force = 140.0 + 160.0 * self.random();
        self.hue = (self.hue + 1.0 + self.random()) % PALETTE.len() as f32;
        let color = self.ink(0.1);
        self.splats.push(Splat::Ink {
            x,
            y,
            dx: angle.cos() * force,
            dy: angle.sin() * force,
            color,
            radius: SPLAT_RADIUS * 2.2,
        });
    }

    /// xorshift32 in [0, 1).
    fn random(&mut self) -> f32 {
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.seed = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }
}
