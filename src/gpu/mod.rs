//! GPU preview path.
//!
//! The CPU `engine::Image` remains the canonical image format: files, EXR,
//! FFmpeg, tracking, export and the image cache all stay unchanged. This
//! module only builds a transient OpenGL texture chain for the viewer. A
//! future 3D scene renderer can live beside it without touching the CPU
//! renderer.

use std::collections::HashSet;
use std::sync::Arc;

use glow::HasContext as _;

use crate::engine::{AlphaState, Image, Renderer};
use crate::model::{Format, Graph, Node, NodeId, NodeKind};

const VERTEX_SRC: &str = r#"#version 330 core
layout(location = 0) in vec2 a_pos;
out vec2 v_uv;
void main() {
    v_uv = vec2(a_pos.x * 0.5 + 0.5, 0.5 - a_pos.y * 0.5);
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const OP_FRAG_SRC: &str = r#"#version 330 core
in vec2 v_uv;
out vec4 frag;
uniform sampler2D u_a;
uniform sampler2D u_b;
uniform int u_op;
uniform vec4 u_p0;
uniform vec4 u_p1;
const float EPS = 1e-7;

vec4 unpremul(vec4 p) {
    if (p.a <= EPS) return vec4(0.0);
    return vec4(p.rgb / p.a, p.a);
}
vec4 premul(vec4 s) { return vec4(s.rgb * s.a, s.a); }
vec3 to_srgb(vec3 c) {
    return mix(c * 12.92, 1.055 * pow(max(c, vec3(0.0)), vec3(1.0 / 2.4)) - 0.055, step(vec3(0.0031308), c));
}
vec3 from_srgb(vec3 c) {
    return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), step(vec3(0.04045), c));
}

void main() {
    vec4 a = texture(u_a, v_uv);
    vec4 b = texture(u_b, v_uv);
    vec4 s = unpremul(a);
    vec4 outc = a;

    // 1  Add
    // 2  Brightness (gain, offset)
    // 3  Contrast around a luma pivot
    // 4  Per-channel contrast
    // 5  Gamma / Expand / Compress
    // 6  Invert
    // 7  Fade to colour
    // 8  Clamp
    // 9  ColorCorrect (lift, gamma, gain, saturation; p1.x = mix)
    // 10 Mix
    // 11 Merge Over with opacity
    // 12 Strength blend: result over baseline
    // 13 ColorSpace
    // 14 Viewer A/B wipe: A on the left of u_p0.x, B on the right
    if (u_op == 1) {
        outc = vec4(a.rgb + u_p0.rgb * u_p0.a, a.a);
    } else if (u_op == 2) {
        s.rgb = s.rgb * u_p0.x + u_p0.y;
        outc = premul(s);
    } else if (u_op == 3) {
        float l = dot(s.rgb, vec3(0.2126, 0.7152, 0.0722));
        s.rgb += vec3((l - u_p0.y) * (u_p0.x - 1.0));
        outc = premul(s);
    } else if (u_op == 4) {
        s.rgb = (s.rgb - 0.5) * u_p0.x + 0.5;
        outc = premul(s);
    } else if (u_op == 5) {
        s.rgb = pow(max(s.rgb, vec3(0.0)), vec3(1.0 / max(u_p0.x, 0.01)));
        outc = premul(s);
    } else if (u_op == 6) {
        outc = mix(a, vec4(a.a - a.rgb, a.a), u_p0.x);
    } else if (u_op == 7) {
        vec3 target = u_p1.rgb * u_p1.a;
        outc = vec4(mix(target, a.rgb, u_p0.x), a.a);
    } else if (u_op == 8) {
        outc = vec4(clamp(a.rgb, u_p0.x, u_p0.y), a.a);
    } else if (u_op == 9) {
        vec3 o = vec3(0.0);
        for (int i = 0; i < 3; ++i) {
            float v = s[i] * u_p0.z + u_p0.x * (1.0 - s[i]);
            o[i] = pow(max(v, 0.0), 1.0 / max(u_p0.y, 0.01));
        }
        float l = dot(o, vec3(0.2126, 0.7152, 0.0722));
        o = vec3(l) + (o - vec3(l)) * u_p0.w;
        vec4 q = premul(vec4(o, s.a));
        outc = mix(a, q, u_p1.x);
    } else if (u_op == 10) {
        outc = mix(a, b, u_p0.x);
    } else if (u_op == 11) {
        vec4 f = a * u_p0.x;
        float fa = clamp(f.a, 0.0, 1.0);
        float ba = clamp(b.a, 0.0, 1.0);
        outc = vec4(f.rgb + b.rgb * (1.0 - fa), fa + ba * (1.0 - fa));
    } else if (u_op == 12) {
        outc = mix(b, a, u_p0.x);
    } else if (u_op == 13) {
        int mode = int(u_p0.x + 0.5);
        if (mode == 0) s.rgb = from_srgb(s.rgb);
        else if (mode == 1) s.rgb = to_srgb(s.rgb);
        else if (mode == 2) s.rgb = (pow(vec3(10.0), clamp(s.rgb, 0.0, 1.0)) - 1.0) / 9.0;
        else s.rgb = log10(1.0 + 9.0 * max(s.rgb, 0.0));
        outc = premul(s);
    } else if (u_op == 14) {
        float split = clamp(u_p0.x, 0.0, 1.0);
        outc = v_uv.x < split ? a : b;
    } else if (u_op == 15) {
        // Associated-alpha boundary: matches Image::as_premultiplied, which
        // scales RGB by clamped alpha and leaves the alpha plane untouched.
        float pa = clamp(a.a, 0.0, 1.0);
        outc = vec4(a.rgb * pa, a.a);
    }
    frag = outc;
}
"#;

/// Display conversion matches `Image::to_rgba8_display`: exposure is in EV
/// stops, then linear-to-sRGB, then the viewer gamma. Keeping this on the GPU avoids
/// a full-frame CPU conversion and a fresh egui texture upload every frame.
const DISPLAY_FRAG_SRC: &str = r#"#version 330 core
in vec2 v_uv;
out vec4 frag;
uniform sampler2D u_tex;
uniform float u_ev;
uniform float u_gamma;
uniform int u_channel;
uniform int u_alpha_state;
const float EPS = 1e-7;
vec3 to_srgb(vec3 c) {
    return mix(c * 12.92, 1.055 * pow(max(c, vec3(0.0)), vec3(1.0 / 2.4)) - 0.055, step(vec3(0.0031308), c));
}
void main() {
    vec4 p = texture(u_tex, v_uv);
    float a = clamp(p.a, 0.0, 1.0);
    float out_a = u_alpha_state == 2 ? 1.0 : a;
    vec3 rgb;
    if (u_alpha_state == 0) {
        float inv = a > EPS ? 1.0 / a : 0.0;
        rgb = p.rgb * inv * u_ev;
    } else {
        rgb = p.rgb * u_ev;
    }
    rgb = pow(to_srgb(max(rgb, vec3(0.0))), vec3(1.0 / max(u_gamma, 0.01)));
    if (u_channel == 1) frag = vec4(vec3(rgb.r), 1.0);
    else if (u_channel == 2) frag = vec4(vec3(rgb.g), 1.0);
    else if (u_channel == 3) frag = vec4(vec3(rgb.b), 1.0);
    else if (u_channel == 4) frag = vec4(vec3(out_a), 1.0);
    else if (u_channel == 5) frag = vec4(rgb, 1.0);
    else frag = vec4(rgb, out_a);
}
"#;

/// A transient float texture owned by `GpuPreview`. Frames are only valid for
/// the current rebuild; they are deleted at the start of the next one.
#[derive(Clone, Copy)]
pub struct Frame {
    surface: usize,
    pub w: usize,
    pub h: usize,
}

struct Surface {
    tex: glow::Texture,
    fbo: glow::Framebuffer,
    w: usize,
    h: usize,
    /// Alpha convention of the pixels currently stored in `tex`. Operation
    /// outputs are always associated; CPU uploads carry their Image's state.
    alpha: AlphaState,
}

struct Resources {
    op_program: glow::Program,
    display_program: glow::Program,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    u_a: glow::UniformLocation,
    u_b: glow::UniformLocation,
    u_op: glow::UniformLocation,
    u_p0: glow::UniformLocation,
    u_p1: glow::UniformLocation,
    u_tex: glow::UniformLocation,
    u_ev: glow::UniformLocation,
    u_gamma: glow::UniformLocation,
    u_channel: glow::UniformLocation,
    u_alpha_state: glow::UniformLocation,
}

/// The preview renderer. All resources belong to eframe's glow context, so
/// no second window or graphics API is created.
pub struct GpuPreview {
    gl: Arc<glow::Context>,
    res: Option<Resources>,
    surfaces: Vec<Surface>,
    /// Number of pooled surfaces handed out by the current render. Reset at
    /// the start of each rebuild so surfaces are reused instead of deleted
    /// and recreated every frame.
    used_surfaces: usize,
    max_texture_size: i32,
    last_error: Option<String>,
}

impl GpuPreview {
    /// Build shaders on the context eframe already owns. Any failure leaves
    /// the preview unavailable and the caller keeps using the CPU path.
    pub fn new(gl: Arc<glow::Context>) -> Self {
        let max_texture_size = unsafe { gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE) }.max(0);
        let extensions = gl.supported_extensions();
        let float_color = extensions.contains("EXT_color_buffer_float")
            || extensions.contains("ARB_color_buffer_float");
        let (res, last_error) = if !float_color {
            (
                None,
                Some("GPU preview needs float framebuffer support".to_string()),
            )
        } else {
            match unsafe { Self::build(&gl) } {
                Ok(res) => (Some(res), None),
                Err(e) => (None, Some(e)),
            }
        };
        Self {
            gl,
            res,
            surfaces: Vec::new(),
            used_surfaces: 0,
            max_texture_size,
            last_error,
        }
    }

    pub fn available(&self) -> bool {
        self.res.is_some()
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    unsafe fn build(gl: &glow::Context) -> Result<Resources, String> {
        let vs = Self::compile(gl, glow::VERTEX_SHADER, VERTEX_SRC)?;
        let op_fs = Self::compile(gl, glow::FRAGMENT_SHADER, OP_FRAG_SRC)?;
        let display_fs = Self::compile(gl, glow::FRAGMENT_SHADER, DISPLAY_FRAG_SRC)?;

        let op_program = match Self::link(gl, vs, op_fs) {
            Ok(p) => p,
            Err(e) => {
                gl.delete_shader(vs);
                gl.delete_shader(op_fs);
                gl.delete_shader(display_fs);
                return Err(e);
            }
        };
        let display_program = match Self::link(gl, vs, display_fs) {
            Ok(p) => p,
            Err(e) => {
                gl.delete_program(op_program);
                gl.delete_shader(vs);
                gl.delete_shader(op_fs);
                gl.delete_shader(display_fs);
                return Err(e);
            }
        };
        gl.delete_shader(vs);
        gl.delete_shader(op_fs);
        gl.delete_shader(display_fs);

        let vao = gl
            .create_vertex_array()
            .map_err(|e| format!("GPU preview VAO: {}", e))?;
        let vbo = gl
            .create_buffer()
            .map_err(|e| format!("GPU preview VBO: {}", e))?;
        gl.bind_vertex_array(Some(vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        let vertices: [f32; 12] = [
            -1.0, -1.0, 1.0, -1.0, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, 1.0, 1.0,
        ];
        let bytes = std::slice::from_raw_parts(
            vertices.as_ptr() as *const u8,
            vertices.len() * std::mem::size_of::<f32>(),
        );
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
        gl.bind_buffer(glow::ARRAY_BUFFER, None);
        gl.bind_vertex_array(None);

        let uniform = |program, name| {
            gl.get_uniform_location(program, name)
                .ok_or_else(|| format!("GPU preview uniform {} not found", name))
        };
        Ok(Resources {
            u_a: uniform(op_program, "u_a")?,
            u_b: uniform(op_program, "u_b")?,
            u_op: uniform(op_program, "u_op")?,
            u_p0: uniform(op_program, "u_p0")?,
            u_p1: uniform(op_program, "u_p1")?,
            u_tex: uniform(display_program, "u_tex")?,
            u_ev: uniform(display_program, "u_ev")?,
            u_gamma: uniform(display_program, "u_gamma")?,
            u_channel: uniform(display_program, "u_channel")?,
            u_alpha_state: uniform(display_program, "u_alpha_state")?,
            op_program,
            display_program,
            vao,
            vbo,
        })
    }

    unsafe fn compile(gl: &glow::Context, kind: u32, src: &str) -> Result<glow::Shader, String> {
        let shader = gl
            .create_shader(kind)
            .map_err(|e| format!("GPU preview shader: {}", e))?;
        gl.shader_source(shader, src);
        gl.compile_shader(shader);
        if !gl.get_shader_compile_status(shader) {
            let log = gl.get_shader_info_log(shader);
            gl.delete_shader(shader);
            return Err(format!("GPU preview shader: {}", log));
        }
        Ok(shader)
    }

    unsafe fn link(
        gl: &glow::Context,
        vs: glow::Shader,
        fs: glow::Shader,
    ) -> Result<glow::Program, String> {
        let program = gl
            .create_program()
            .map_err(|e| format!("GPU preview program: {}", e))?;
        gl.attach_shader(program, vs);
        gl.attach_shader(program, fs);
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("GPU preview link: {}", log));
        }
        Ok(program)
    }

    /// Try to build a GPU texture chain for `id`. Returns `None` on any
    /// unsupported node or GPU error; the caller then uses the CPU renderer.
    pub fn render(
        &mut self,
        renderer: &mut Renderer,
        g: &Graph,
        id: NodeId,
        frame: i32,
        fmt: &Format,
    ) -> Option<Frame> {
        if !self.available() {
            return None;
        }
        self.used_surfaces = 0;
        let mut visited = HashSet::new();
        let out = self.eval(renderer, g, id, frame, fmt, &mut visited, 0);
        if out.is_none() {
            self.clear_surfaces();
        } else {
            self.trim_surfaces();
        }
        out
    }

    fn eval(
        &mut self,
        renderer: &mut Renderer,
        g: &Graph,
        id: NodeId,
        frame: i32,
        fmt: &Format,
        visited: &mut HashSet<NodeId>,
        depth: usize,
    ) -> Option<Frame> {
        if depth > 64 || !visited.insert(id) {
            return None;
        }
        let (node, errors) = crate::script::eval_node_with_errors(g.node(id)?, g, fmt, frame as f32);
        for error in errors {
            renderer.report_expression_error(error.to_string());
        }
        let out = if node.bypass {
            self.eval_input(renderer, g, &node, 0, frame, fmt, visited, depth)
                .or_else(|| self.blank(fmt))
        } else if node.kind == NodeKind::Viewer && node.b("compare") {
            // A/B wipe is a display operation, so it belongs in the preview
            // path too. Mismatched buffer sizes fall back to the CPU resize.
            self.viewer_compare(renderer, g, &node, frame, fmt, visited, depth)
                .or_else(|| self.cpu_frame(renderer, g, id, frame, fmt))
        } else if matches!(node.kind, NodeKind::Null | NodeKind::Viewer) {
            self.eval_input(renderer, g, &node, 0, frame, fmt, visited, depth)
                .or_else(|| self.blank(fmt))
        } else if !self.gpu_allowed(&node) || self.has_mask(&node) {
            self.cpu_frame(renderer, g, id, frame, fmt)
        } else {
            self.eval_op(renderer, g, &node, frame, fmt, visited, depth)
                .or_else(|| self.cpu_frame(renderer, g, id, frame, fmt))
        };
        visited.remove(&id);
        out
    }

    fn eval_input(
        &mut self,
        renderer: &mut Renderer,
        g: &Graph,
        node: &Node,
        slot: usize,
        frame: i32,
        fmt: &Format,
        visited: &mut HashSet<NodeId>,
        depth: usize,
    ) -> Option<Frame> {
        node.inputs
            .get(slot)
            .copied()
            .flatten()
            .and_then(|src| self.eval(renderer, g, src, frame, fmt, visited, depth + 1))
    }

    fn gpu_allowed(&self, node: &Node) -> bool {
        if !node.kind.gpu_preview_toggle() {
            return false;
        }
        // Old projects are migrated on load, but treat a missing parameter as
        // enabled so a freshly deserialised node still previews correctly.
        node.param("gpu")
            .map(|p| p.value.as_bool())
            .unwrap_or(true)
    }

    fn has_mask(&self, node: &Node) -> bool {
        let slot = node.kind.mask_slot();
        slot != usize::MAX && node.inputs.get(slot).copied().flatten().is_some()
    }

    fn viewer_compare(
        &mut self,
        renderer: &mut Renderer,
        g: &Graph,
        node: &Node,
        frame: i32,
        fmt: &Format,
        visited: &mut HashSet<NodeId>,
        depth: usize,
    ) -> Option<Frame> {
        let a = self.eval_input(renderer, g, node, 0, frame, fmt, visited, depth)?;
        let b = self.eval_input(renderer, g, node, 1, frame, fmt, visited, depth)?;
        self.apply(14, a, b, node.f("wipe"), 0.0, 0.0)
    }

    fn eval_op(
        &mut self,
        renderer: &mut Renderer,
        g: &Graph,
        node: &Node,
        frame: i32,
        fmt: &Format,
        visited: &mut HashSet<NodeId>,
        depth: usize,
    ) -> Option<Frame> {
        let a = self.eval_input(renderer, g, node, 0, frame, fmt, visited, depth)?;
        let (result, baseline) = match node.kind {
            NodeKind::Merge => {
                if node.e("mode") != 0 {
                    return None;
                }
                // CPU Merge converts Straight inputs at the boundary. Do the
                // same before the Over shader so GPU preview and CPU render
                // agree on the same graph.
                let a = self.ensure_premultiplied(a)?;
                let b = self.eval_input(renderer, g, node, 1, frame, fmt, visited, depth)?;
                let b = self.ensure_premultiplied(b)?;
                let out = self.apply(11, a, b, node.f("opacity"), 0.0, 0.0)?;
                (out, b)
            }
            _ => {
                let (op, p0, p1) = match node.kind {
                    NodeKind::Add => (1, node.c("color"), [0.0; 4]),
                    NodeKind::Brightness => (
                        2,
                        [node.f("gain"), node.f("offset"), 0.0, 0.0],
                        [0.0; 4],
                    ),
                    NodeKind::ContrastLum => (
                        3,
                        [node.f("contrast"), node.f("pivot"), 0.0, 0.0],
                        [0.0; 4],
                    ),
                    NodeKind::ContrastRGB => (4, [node.f("contrast"), 0.0, 0.0, 0.0], [0.0; 4]),
                    NodeKind::Gamma => (5, [node.f("gamma"), 0.0, 0.0, 0.0], [0.0; 4]),
                    NodeKind::Expand => (5, [1.0 + node.f("amount") * 2.0, 0.0, 0.0, 0.0], [0.0; 4]),
                    NodeKind::Compress => (
                        5,
                        [1.0 / (1.0 + node.f("amount") * 2.0), 0.0, 0.0, 0.0],
                        [0.0; 4],
                    ),
                    NodeKind::Invert => (6, [node.f("amount"), 0.0, 0.0, 0.0], [0.0; 4]),
                    NodeKind::Fade => (
                        7,
                        [node.f("amount").clamp(0.0, 1.0), 0.0, 0.0, 0.0],
                        node.c("color"),
                    ),
                    NodeKind::Clamp => (
                        8,
                        [node.f("low"), node.f("high"), 0.0, 0.0],
                        [0.0; 4],
                    ),
                    NodeKind::ColorCorrect => (
                        9,
                        [
                            node.f("lift"),
                            node.f("gamma"),
                            node.f("gain"),
                            node.f("saturation"),
                        ],
                        [1.0, 0.0, 0.0, 0.0],
                    ),
                    NodeKind::ColorSpace => {
                        // Mode 4 is an OpenColorIO chain. The preview shader
                        // only knows the four transfer functions, so the CPU
                        // path has to own it.
                        if node.e("mode") == 4 {
                            return None;
                        }
                        (
                            13,
                            [node.e("mode") as f32, 0.0, 0.0, 0.0],
                            [0.0; 4],
                        )
                    }
                    _ => return None,
                };
                let out = self.unary(op, a, p0, p1)?;
                (out, a)
            }
        };
        // The CPU path clamps Strength to [0, 1]; mirror that here so an
        // out-of-range value cannot extrapolate past the two images.
        let strength = node
            .param("strength")
            .map(|p| p.value.as_f32())
            .unwrap_or(1.0)
            .clamp(0.0, 1.0);
        if strength >= 0.999999 {
            Some(result)
        } else {
            self.apply(12, result, baseline, strength, 0.0, 0.0)
        }
    }

    /// Convert a Straight frame to associated alpha before an operation that
    /// requires it, matching `Image::as_premultiplied`.
    fn ensure_premultiplied(&mut self, frame: Frame) -> Option<Frame> {
        if self.surfaces.get(frame.surface)?.alpha != AlphaState::Straight {
            return Some(frame);
        }
        let target = self.push_surface(frame.w, frame.h).ok()?;
        self.set_uniforms(15, [0.0; 4], [0.0; 4]);
        self.run_op(frame, frame, target);
        Some(target)
    }

    fn unary(&mut self, op: i32, a: Frame, p0: [f32; 4], p1: [f32; 4]) -> Option<Frame> {
        let target = self.push_surface(a.w, a.h).ok()?;
        self.set_uniforms(op, p0, p1);
        self.run_op(a, a, target);
        Some(target)
    }

    fn apply(
        &mut self,
        op: i32,
        a: Frame,
        b: Frame,
        p0x: f32,
        p0y: f32,
        _p0z: f32,
    ) -> Option<Frame> {
        if a.w != b.w || a.h != b.h {
            return None;
        }
        let target = self.push_surface(a.w, a.h).ok()?;
        self.set_uniforms(op, [p0x, p0y, 0.0, 0.0], [0.0; 4]);
        self.run_op(a, b, target);
        Some(target)
    }

    fn set_uniforms(&self, op: i32, p0: [f32; 4], p1: [f32; 4]) {
        let Some(res) = self.res.as_ref() else { return };
        let gl = &self.gl;
        unsafe {
            gl.use_program(Some(res.op_program));
            gl.uniform_1_i32(Some(&res.u_op), op);
            gl.uniform_4_f32(Some(&res.u_p0), p0[0], p0[1], p0[2], p0[3]);
            gl.uniform_4_f32(Some(&res.u_p1), p1[0], p1[1], p1[2], p1[3]);
            gl.uniform_1_i32(Some(&res.u_a), 0);
            gl.uniform_1_i32(Some(&res.u_b), 1);
        }
    }

    fn run_op(&self, a: Frame, b: Frame, target: Frame) {
        let Some(res) = self.res.as_ref() else { return };
        let gl = &self.gl;
        unsafe {
            gl.bind_vertex_array(Some(res.vao));
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.surfaces[target.surface].fbo));
            gl.viewport(0, 0, target.w as i32, target.h as i32);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.surfaces[a.surface].tex));
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.surfaces[b.surface].tex));
            gl.draw_arrays(glow::TRIANGLES, 0, 6);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.bind_vertex_array(None);
            gl.use_program(None);
        }
    }

    fn cpu_frame(
        &mut self,
        renderer: &mut Renderer,
        g: &Graph,
        id: NodeId,
        frame: i32,
        fmt: &Format,
    ) -> Option<Frame> {
        let img = renderer.render(g, id, frame, fmt)?;
        self.upload(&img).ok()
    }

    fn blank(&mut self, fmt: &Format) -> Option<Frame> {
        let img = Image::new(fmt.width as usize, fmt.height as usize);
        self.upload(&img).ok()
    }

    fn upload(&mut self, img: &Image) -> Result<Frame, String> {
        if self.max_texture_size > 0
            && (img.w as i32 > self.max_texture_size || img.h as i32 > self.max_texture_size)
        {
            return Err("image exceeds GPU texture size".into());
        }
        let surface = self.push_surface(img.w, img.h)?;
        // `px` is already a contiguous array of RGBA f32 quadruples, so the
        // upload can read it directly instead of allocating and copying a
        // second full-frame buffer just to flatten it.
        let pixels = img.px.as_slice();
        let gl = &self.gl;
        let tex = self.surfaces[surface.surface].tex;
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            let bytes = std::slice::from_raw_parts(
                pixels.as_ptr() as *const u8,
                std::mem::size_of_val(pixels),
            );
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                img.w as i32,
                img.h as i32,
                glow::RGBA,
                glow::FLOAT,
                glow::PixelUnpackData::Slice(bytes),
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
        self.surfaces[surface.surface].alpha = img.alpha_state;
        Ok(surface)
    }

    fn push_surface(&mut self, w: usize, h: usize) -> Result<Frame, String> {
        let index = self.used_surfaces;
        if let Some(existing) = self.surfaces.get(index) {
            if existing.w == w && existing.h == h {
                // Same dimensions: reuse the pooled texture and framebuffer as
                // a render target instead of recreating GL objects per frame.
                self.surfaces[index].alpha = AlphaState::Premultiplied;
                self.used_surfaces = index + 1;
                return Ok(Frame { surface: index, w, h });
            }
        }
        let surface = unsafe { self.create_surface(w, h)? };
        if index < self.surfaces.len() {
            let old = std::mem::replace(&mut self.surfaces[index], surface);
            unsafe { self.delete_surface(&old) };
        } else {
            self.surfaces.push(surface);
        }
        self.used_surfaces = index + 1;
        Ok(Frame { surface: index, w, h })
    }

    fn trim_surfaces(&mut self) {
        while self.surfaces.len() > self.used_surfaces {
            if let Some(surface) = self.surfaces.pop() {
                unsafe { self.delete_surface(&surface) };
            }
        }
    }

    unsafe fn delete_surface(&self, surface: &Surface) {
        self.gl.delete_framebuffer(surface.fbo);
        self.gl.delete_texture(surface.tex);
    }

    unsafe fn create_surface(&self, w: usize, h: usize) -> Result<Surface, String> {
        let gl = &self.gl;
        let tex = gl
            .create_texture()
            .map_err(|e| format!("GPU preview texture: {}", e))?;
        let fbo = gl
            .create_framebuffer()
            .map_err(|e| format!("GPU preview framebuffer: {}", e))?;
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA32F as i32,
            w as i32,
            h as i32,
            0,
            glow::RGBA,
            glow::FLOAT,
            None,
        );
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(tex),
            0,
        );
        let complete = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.bind_texture(glow::TEXTURE_2D, None);
        if !complete {
            gl.delete_framebuffer(fbo);
            gl.delete_texture(tex);
            return Err("float framebuffer incomplete".into());
        }
        Ok(Surface {
            tex,
            fbo,
            w,
            h,
            alpha: AlphaState::Premultiplied,
        })
    }

    fn clear_surfaces(&mut self) {
        let gl = &self.gl;
        for s in self.surfaces.drain(..) {
            unsafe {
                gl.delete_framebuffer(s.fbo);
                gl.delete_texture(s.tex);
            }
        }
        self.used_surfaces = 0;
    }

    /// Build an egui paint callback that draws this texture directly, without
    /// reading the result back to the CPU or allocating an egui `ColorImage`.
    pub fn paint_callback(
        &self,
        frame: Frame,
        rect: egui::Rect,
        exposure: f32,
        gamma: f32,
        channel: usize,
        alpha_state: AlphaState,
    ) -> Option<egui::PaintCallback> {
        let res = self.res.as_ref()?;
        let tex = self.surfaces.get(frame.surface)?.tex;
        let program = res.display_program;
        let vao = res.vao;
        let u_tex = res.u_tex.clone();
        let u_ev = res.u_ev.clone();
        let u_gamma = res.u_gamma.clone();
        let u_channel = res.u_channel.clone();
        let u_alpha_state = res.u_alpha_state.clone();
        // Match Image::to_rgba8: exposure is EV stops and gamma has a floor.
        let ev = 2.0f32.powf(exposure.clamp(-10.0, 10.0));
        let gamma = gamma.max(0.01);
        let callback = egui_glow::CallbackFn::new(move |_info, painter| {
            let gl = painter.gl();
            unsafe {
                gl.disable(glow::BLEND);
                gl.disable(glow::DEPTH_TEST);
                gl.use_program(Some(program));
                gl.bind_vertex_array(Some(vao));
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                gl.uniform_1_i32(Some(&u_tex), 0);
                gl.uniform_1_f32(Some(&u_ev), ev);
                gl.uniform_1_f32(Some(&u_gamma), gamma);
                gl.uniform_1_i32(Some(&u_channel), channel as i32);
                gl.uniform_1_i32(Some(&u_alpha_state), alpha_state.gpu_code());
                gl.draw_arrays(glow::TRIANGLES, 0, 6);
                gl.bind_texture(glow::TEXTURE_2D, None);
                gl.bind_vertex_array(None);
                gl.use_program(None);
                gl.enable(glow::BLEND);
            }
        });
        Some(egui::PaintCallback {
            rect,
            callback: Arc::new(callback),
        })
    }
}

impl Drop for GpuPreview {
    fn drop(&mut self) {
        self.clear_surfaces();
        if let Some(res) = self.res.take() {
            unsafe {
                self.gl.delete_buffer(res.vbo);
                self.gl.delete_vertex_array(res.vao);
                self.gl.delete_program(res.op_program);
                self.gl.delete_program(res.display_program);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DISPLAY_FRAG_SRC, OP_FRAG_SRC};

    #[test]
    fn merge_over_shader_keeps_unclamped_rgb_and_premultiplies_straight_inputs() {
        assert!(OP_FRAG_SRC.contains(
            "outc = vec4(f.rgb + b.rgb * (1.0 - fa), fa + ba * (1.0 - fa));"
        ));
        assert!(OP_FRAG_SRC.contains("outc = vec4(a.rgb * pa, a.a);"));
    }

    #[test]
    fn display_shader_unpremultiplies_rgb_and_supports_opaque_rgb() {
        assert!(DISPLAY_FRAG_SRC.contains("uniform int u_alpha_state;"));
        assert!(DISPLAY_FRAG_SRC.contains("float inv = a > EPS ? 1.0 / a : 0.0;"));
        assert!(DISPLAY_FRAG_SRC.contains("rgb = p.rgb * inv * u_ev;"));
        assert!(DISPLAY_FRAG_SRC.contains("rgb = p.rgb * u_ev;"));
        assert!(DISPLAY_FRAG_SRC.contains("else if (u_channel == 5) frag = vec4(rgb, 1.0);"));
        assert!(DISPLAY_FRAG_SRC.contains("else frag = vec4(rgb, out_a);"));
    }
}
