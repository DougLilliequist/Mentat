//! The patch itself, drawn with wgpu: instanced boxes (frames,
//! devices, code texture) and instanced cords, bezier or straight. egui only adds text.

use eframe::egui::{self, Color32, Pos2, Rect};
use eframe::egui_wgpu::{self, wgpu};
use std::sync::Arc;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Box2 {
    pub rect: [f32; 4],
    pub fill: [u8; 4],
    /// Fill above `split`.
    pub head: [u8; 4],
    pub stroke: [u8; 4],
    /// Share of its pixels that are there, picked by an ordered dither.
    pub show: f32,
    /// Points.
    pub stroke_width: f32,
    /// 0 solid outline, 1 dashed.
    pub dash: f32,
    /// World units from the top.
    pub split: f32,
}

impl Box2 {
    pub fn new(r: Rect, show: f32, fill: Color32) -> Self {
        Box2 {
            rect: [r.min.x, r.min.y, r.max.x, r.max.y],
            fill: fill.to_array(),
            head: fill.to_array(),
            stroke: [0; 4],
            show,
            stroke_width: 0.0,
            dash: 0.0,
            split: 0.0,
        }
    }

    pub fn stroke(mut self, width: f32, c: Color32) -> Self {
        (self.stroke_width, self.stroke) = (width, c.to_array());
        self
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Cord {
    Solid = 0,
    /// Max draws signal cords striped; ours carry events.
    Striped = 1,
    /// Planned, not there yet.
    Dashed = 2,
    /// Light runs down it, from whoever provides to whoever uses.
    Flowing = 3,
    /// A request over the web: fine dots, as on a network diagram.
    Dotted = 4,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Wire2 {
    ends: [f32; 4],
    /// Drawn part of the curve, for cords that write themselves in. For a straight piece, how far along
    /// the whole cord it starts, so stripes run on around corners.
    range: [f32; 2],
    width: f32,
    cord: f32,
    /// How far the control points drop, world units. Negative: a straight piece.
    bend: f32,
    /// How far its stripes or lights have moved, points.
    pub moved: f32,
    color: [u8; 4],
    color2: [u8; 4],
}

impl Wire2 {
    pub fn new(a: Pos2, b: Pos2, range: [f32; 2], width: f32, cord: Cord, color: Color32, color2: Color32) -> Self {
        let d = b - a;
        let bend = (d.y.abs() * 0.5).max(d.x.abs() * 0.12).clamp(14.0, 260.0);
        Wire2 { ends: [a.x, a.y, b.x, b.y], range, width, cord: cord as u8 as f32, bend, moved: 0.0, color: color.to_array(), color2: color2.to_array() }
    }
}

impl Wire2 {
    /// One straight piece of a cord, which starts `along` world units into it.
    pub fn piece(self, a: Pos2, b: Pos2, along: f32) -> Self {
        Wire2 { ends: [a.x, a.y, b.x, b.y], range: [along, 0.0], bend: -1.0, ..self }
    }
}

#[derive(Default)]
pub struct Frame {
    pub back: Vec<Box2>,
    pub wires: Vec<Wire2>,
    pub front: Vec<Box2>,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    center: [f32; 2],
    half: [f32; 2],
    zoom: f32,
    ppp: f32,
    srgb: f32,
    /// 1 at rest: edges land on whole pixels. Under way that would make every one of them jump by itself.
    crisp: f32,
}

const WGSL: &str = r#"
struct U { center: vec2f, half: vec2f, zoom: f32, ppp: f32, srgb: f32, crisp: f32 }
@group(0) @binding(0) var<uniform> u: U;

// Points, relative to the middle of the view.
fn to_view(w: vec2f) -> vec2f { return (w - u.center) * u.zoom; }
fn to_clip(p: vec2f) -> vec4f { return vec4f(p.x / u.half.x, -p.y / u.half.y, 0.0, 1.0); }
// Colours arrive premultiplied and gamma-encoded, as egui blends them.
fn out_color(c: vec4f) -> vec4f {
    if (u.srgb < 0.5 || c.a <= 0.0) { return c; }
    let s = c.rgb / c.a;
    return vec4f(select(pow((s + 0.055) / 1.055, vec3f(2.4)), s / 12.92, s <= vec3f(0.04045)) * c.a, c.a);
}

// The portfolio's dither (its scene.wgsl): an 8x8 Bayer threshold in (0, 1), finest bit pair first.
fn bayer2(x: u32, y: u32) -> u32 { return 2u * ((x ^ y) & 1u) + (y & 1u); }
fn bayer8(pos: vec2f, cell: f32) -> f32 {
    let c = vec2u(floor(pos / max(round(cell * u.ppp), 1.0)));
    return (f32(16u * bayer2(c.x, c.y) + 4u * bayer2(c.x >> 1u, c.y >> 1u) + bayer2(c.x >> 2u, c.y >> 2u)) + 0.5) / 64.0;
}

struct BoxV {
    @builtin(position) pos: vec4f,
    @location(0) p: vec2f,
    @location(1) @interpolate(flat) half: vec2f,
    @location(2) @interpolate(flat) fill: vec4f,
    @location(3) @interpolate(flat) head: vec4f,
    @location(4) @interpolate(flat) stroke: vec4f,
    @location(5) @interpolate(flat) params: vec4f,
}

@vertex fn box_vs(@builtin(vertex_index) i: u32, @location(0) rect: vec4f, @location(1) fill: vec4f, @location(2) head: vec4f,
                  @location(3) stroke: vec4f, @location(4) params: vec4f) -> BoxV {
    let corner = vec2f(f32(i & 1u), f32(i >> 1u)) * 2.0 - 1.0;
    var a = to_view(rect.xy);
    var b = to_view(rect.zw);
    if (params.y > 0.0 && u.crisp > 0.5) {
        a = round((a + u.half) * u.ppp) / u.ppp - u.half;
        b = round((b + u.half) * u.ppp) / u.ppp - u.half;
    }
    let half = max((b - a) * 0.5, vec2f(0.0));
    var o: BoxV;
    o.p = corner * (half + params.y + 1.0);
    o.half = half;
    o.pos = to_clip((a + b) * 0.5 + o.p);
    o.fill = fill;
    o.head = head;
    o.stroke = stroke;
    o.params = vec4f(params.x, params.y, params.z, params.w * u.zoom);
    return o;
}

@fragment fn box_fs(v: BoxV) -> @location(0) vec4f {
    if (v.params.x < 1.0 && bayer8(v.pos.xy, 2.0) >= v.params.x) { discard; }
    let q = abs(v.p) - v.half;
    let d = max(q.x, q.y) * u.ppp;
    let inside = clamp(0.5 - d, 0.0, 1.0);
    let split = clamp((v.p.y + v.half.y - v.params.w) * u.ppp + 0.5, 0.0, 1.0);
    var c = mix(v.head, v.fill, split) * inside;
    if (v.params.y > 0.0) {
        // Centred on the edge.
        let w = v.params.y * u.ppp * 0.5;
        var s = clamp(w + 0.5 - abs(d), 0.0, 1.0);
        if (v.params.z > 0.5) {
            // Dashes run along whichever side is nearest, and turn the corner together.
            let along = select(v.p.x * sign(-v.p.y), v.p.y * sign(v.p.x), q.x > q.y);
            s *= smoothstep(0.0, 0.15, abs(fract(along / 9.0) - 0.5) - 0.2);
        }
        c = v.stroke * s + c * (1.0 - v.stroke.a * s);
    }
    return out_color(c);
}

struct WireV {
    @builtin(position) pos: vec4f,
    @location(0) side: f32,
    @location(1) along: f32,
    @location(2) @interpolate(flat) params: vec4f,
    @location(3) @interpolate(flat) color: vec4f,
    @location(4) @interpolate(flat) color2: vec4f,
}

fn bezier(a: vec2f, b: vec2f, bend: f32, t: f32) -> vec2f {
    let s = 1.0 - t;
    let c = a + vec2f(0.0, bend);
    let d = b - vec2f(0.0, bend);
    return s * s * s * a + 3.0 * s * s * t * c + 3.0 * s * t * t * d + t * t * t * b;
}

// Points between one light and the next.
const PULSE = 160.0;
// How much wider it makes the cord, in points.
const SWELL = 1.8;
const SEGMENTS = 64u;
// A cord turns near its ends and runs straight between, so most of the segments belong there.
fn spaced(x: f32) -> f32 { return x * x * (3.0 - 2.0 * x); }

@vertex fn wire_vs(@builtin(vertex_index) i: u32, @location(0) ends: vec4f, @location(1) shape: vec4f, @location(2) more: vec2f,
                   @location(3) color: vec4f, @location(4) color2: vec4f) -> WireV {
    let a = to_view(ends.xy);
    let b = to_view(ends.zw);
    let bend = more.x * u.zoom;
    let k = i >> 1u;
    let t = mix(shape.x, shape.y, spaced(f32(k) / f32(SEGMENTS)));
    let e = 0.002;
    let p = bezier(a, b, bend, t);
    let tangent = bezier(a, b, bend, t + e) - bezier(a, b, bend, t - e);
    let n = normalize(vec2f(-tangent.y, tangent.x) + vec2f(1e-6, 0.0));
    var o: WireV;
    // True length, so stripes are even where the curve bunches up.
    var s = 0.0;
    if (shape.w > 0.5) {
        var last = bezier(a, b, bend, 0.0);
        for (var j = 1u; j <= k; j++) {
            let q = bezier(a, b, bend, t * spaced(f32(j) / f32(max(k, 1u))));
            s += distance(q, last);
            last = q;
        }
    }
    let reach = shape.z * 0.5 + 1.0 + select(0.0, SWELL * 0.5, shape.w > 2.5);
    o.side = (f32(i & 1u) * 2.0 - 1.0) * reach;
    o.along = s - more.y;
    o.pos = to_clip(p + n * o.side);
    if (more.x < 0.0) {
        // Long enough to fill the corner it shares with the next piece.
        // Whole pixels wide: an even number of them from a line between pixels, an odd number from the middle of one.
        let odd = 0.5 * f32(u32(round(shape.z * u.ppp)) % 2u);
        let p0 = select(a, (round((a + u.half) * u.ppp - odd) + odd) / u.ppp - u.half, u.crisp > 0.5);
        let p1 = select(b, (round((b + u.half) * u.ppp - odd) + odd) / u.ppp - u.half, u.crisp > 0.5);
        let long = distance(p0, p1);
        let dir = (p1 - p0) / max(long, 1e-4);
        let at = mix(-shape.z * 0.5, long + shape.z * 0.5, f32(k) / f32(SEGMENTS));
        o.along = shape.x * u.zoom + at - more.y;
        o.pos = to_clip(p0 + dir * at + vec2f(-dir.y, dir.x) * o.side);
    }
    o.params = shape;
    o.color = color;
    o.color2 = color2;
    return o;
}

@fragment fn wire_fs(v: WireV) -> @location(0) vec4f {
    var width = v.params.z;
    var c = v.color;
    if (v.params.w > 2.5 && v.params.w < 3.5) {
        // Sharp in front, with a tail, so a still picture tells the direction too.
        let f = fract(v.along / PULSE);
        let tail = clamp((f - 1.0) * PULSE / 52.0 + 1.0, 0.0, 1.0);
        // The alpha of its colour is how much of it there is.
        let light = step(bayer8(v.pos.xy, 1.0), tail * tail * v.color2.a);
        c = mix(v.color, vec4f(v.color2.rgb, 1.0), light);
        width += SWELL * light;
    } else if (v.params.w > 0.5) {
        // Stripes and dashes every 10 points; a web request's dots every 4.
        let period = select(10.0, 4.0, v.params.w > 3.5);
        let edge = fwidth(v.along) / period;
        let f = fract(v.along / period);
        c = mix(v.color, v.color2, smoothstep(0.5 - edge, 0.5 + edge, f));
    }
    return out_color(c * clamp((width * 0.5 - abs(v.side)) * u.ppp + 0.5, 0.0, 1.0));
}
"#;

struct Pool {
    buf: wgpu::Buffer,
    count: u32,
}

impl Pool {
    fn new(device: &wgpu::Device, size: u64) -> Self {
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mentat-instances"),
            size,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Pool { buf, count: 0 }
    }

    fn fill<T: bytemuck::Pod>(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[T]) {
        let bytes: &[u8] = bytemuck::cast_slice(data);
        if bytes.len() as u64 > self.buf.size() {
            *self = Pool::new(device, (bytes.len() as u64).next_power_of_two());
        }
        queue.write_buffer(&self.buf, 0, bytes);
        self.count = data.len() as u32;
    }
}

struct Gpu {
    boxes: wgpu::RenderPipeline,
    cords: wgpu::RenderPipeline,
    ubuf: wgpu::Buffer,
    bind: wgpu::BindGroup,
    back: Pool,
    wires: Pool,
    front: Pool,
    srgb: bool,
    /// What is in there now.
    frame: Option<Arc<Frame>>,
}

pub fn install(rs: &egui_wgpu::RenderState) {
    let device = &rs.device;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("mentat"),
        source: wgpu::ShaderSource::Wgsl(WGSL.into()),
    });
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("mentat"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        }],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("mentat"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pipeline = |vs: &str, fs: &str, stride: usize, attributes: &[wgpu::VertexAttribute]| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(vs),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some(vs),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: stride as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes,
                })],
            },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(fs),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: rs.target_format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let boxes = pipeline(
        "box_vs",
        "box_fs",
        size_of::<Box2>(),
        &wgpu::vertex_attr_array![0 => Float32x4, 1 => Unorm8x4, 2 => Unorm8x4, 3 => Unorm8x4, 4 => Float32x4],
    );
    let cords = pipeline(
        "wire_vs",
        "wire_fs",
        size_of::<Wire2>(),
        &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x2, 3 => Unorm8x4, 4 => Unorm8x4],
    );
    let ubuf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("mentat-uniforms"),
        size: size_of::<Uniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("mentat"),
        layout: &bgl,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() }],
    });
    let [back, wires, front] = [4096, 65536, 1 << 20].map(|n| Pool::new(device, n));
    let srgb = rs.target_format.is_srgb();
    rs.renderer.write().callback_resources.insert(Gpu { boxes, cords, ubuf, bind, back, wires, front, srgb, frame: None });
}

struct Paint {
    frame: Arc<Frame>,
    uniforms: Uniforms,
}

pub fn callback(rect: Rect, frame: Frame, center: Pos2, zoom: f32, ppp: f32, crisp: bool) -> egui::Shape {
    let half = [rect.width() * 0.5, rect.height() * 0.5];
    let uniforms = Uniforms { center: center.into(), half, zoom, ppp, srgb: 0.0, crisp: crisp as u8 as f32 };
    egui_wgpu::Callback::new_paint_callback(rect, Paint { frame: Arc::new(frame), uniforms }).into()
}

impl egui_wgpu::CallbackTrait for Paint {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(g) = resources.get_mut::<Gpu>() {
            let u = Uniforms { srgb: g.srgb as u8 as f32, ..self.uniforms };
            queue.write_buffer(&g.ubuf, 0, bytemuck::bytes_of(&u));
            if g.frame.as_ref().is_some_and(|f| Arc::ptr_eq(f, &self.frame)) {
                return Vec::new();
            }
            g.frame = Some(self.frame.clone());
            g.back.fill(device, queue, &self.frame.back);
            g.wires.fill(device, queue, &self.frame.wires);
            g.front.fill(device, queue, &self.frame.front);
        }
        Vec::new()
    }

    fn paint(&self, _info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &egui_wgpu::CallbackResources) {
        let Some(g) = resources.get::<Gpu>() else { return };
        pass.set_bind_group(0, &g.bind, &[]);
        for (pipeline, pool, vertices) in [(&g.boxes, &g.back, 4), (&g.cords, &g.wires, 130), (&g.boxes, &g.front, 4)] {
            if pool.count > 0 {
                pass.set_pipeline(pipeline);
                pass.set_vertex_buffer(0, pool.buf.slice(..));
                pass.draw(0..vertices, 0..pool.count);
            }
        }
    }
}
