use eframe::egui_glow;
use eframe::glow::{self, HasContext};
use egui::{PaintCallback, Rect};
use std::sync::{Arc, Mutex};

const VERT: &str = r#"#version 130
in vec2 p;
void main() {
    gl_Position = vec4(p, 0.0, 1.0);
}
"#;

// Verbatim fragment shader copied from XSWARE's `iv-halftone.js`.
const FRAG: &str = r#"#version 130
precision highp float;
uniform vec2 uRes;
uniform float uTime;
uniform vec2 uMouse;
uniform float uHover;
uniform float uIntro;
uniform float uCell;
uniform vec3 uGround;
uniform vec3 uFlow;
uniform vec3 uHot;
uniform float uScroll;
out vec4 outColor;

float flow(vec2 p, float t) {
    vec2 w = p * 2.0;
    for (int i = 1; i < 6; i++) {
        float fi = float(i);
        w += vec2(
            0.85 / fi * sin(fi * w.y * 1.2 + t * 0.42 + fi * 2.3),
            0.70 / fi * cos(fi * w.x * 1.05 - t * 0.31 + fi * 1.1)
        );
    }
    float b = 0.5 + 0.5 * sin(w.x * 2.6 - w.y * 1.7);
    return smoothstep(0.15, 1.0, pow(b, 2.2));
}

void main() {
    float a = 0.5236;
    mat2 R = mat2(cos(a), -sin(a), sin(a), cos(a));
    vec2 px = R * gl_FragCoord.xy;
    vec2 cell = floor(px / uCell);
    vec2 cc = (cell + 0.5) * uCell;
    vec2 sh = vec2(0.0, uScroll / uRes.y);
    vec2 cs = (cc * R - 0.5 * uRes) / uRes.y + sh;
    vec2 p = (gl_FragCoord.xy - 0.5 * uRes) / uRes.y + sh;
    float I = flow(cs, uTime);
    float md = length(cs - sh - uMouse);
    I = clamp(I + uHover * 0.55 * exp(-md * md * 14.0), 0.0, 1.0);
    I *= uIntro;
    float r = sqrt(I) * 0.54 * uCell;
    float d = length(px - cc);
    float dotm = 1.0 - smoothstep(r - 1.0, r + 0.6, d);
    float g = flow(p, uTime) * uIntro;
    vec3 col = uGround + uFlow * g * 0.16;
    vec3 ink = mix(uFlow, uHot, smoothstep(0.7, 1.0, I) * 0.85);
    col = mix(col, ink, dotm);
    vec2 uv = gl_FragCoord.xy / uRes;
    col *= mix(0.6, 1.0, smoothstep(1.1, 0.3, length((uv - 0.5) * vec2(1.0, 1.25))));
    outColor = vec4(col, 1.0);
}
"#;

struct GlState {
    program: glow::Program,
    vao: glow::VertexArray,
    u_res: Option<glow::UniformLocation>,
    u_time: Option<glow::UniformLocation>,
    u_mouse: Option<glow::UniformLocation>,
    u_hover: Option<glow::UniformLocation>,
    u_intro: Option<glow::UniformLocation>,
    u_cell: Option<glow::UniformLocation>,
    u_ground: Option<glow::UniformLocation>,
    u_flow: Option<glow::UniformLocation>,
    u_hot: Option<glow::UniformLocation>,
    u_scroll: Option<glow::UniformLocation>,
}

impl GlState {
    unsafe fn new(gl: &glow::Context) -> Result<Self, String> {
        let program = gl.create_program()?;
        let vs = gl.create_shader(glow::VERTEX_SHADER)?;
        gl.shader_source(vs, VERT);
        gl.compile_shader(vs);
        if !gl.get_shader_compile_status(vs) {
            let log = gl.get_shader_info_log(vs);
            gl.delete_shader(vs);
            return Err(format!("halftone VS: {log}"));
        }
        let fs = gl.create_shader(glow::FRAGMENT_SHADER)?;
        gl.shader_source(fs, FRAG);
        gl.compile_shader(fs);
        if !gl.get_shader_compile_status(fs) {
            let log = gl.get_shader_info_log(fs);
            gl.delete_shader(vs);
            gl.delete_shader(fs);
            return Err(format!("halftone FS: {log}"));
        }
        gl.attach_shader(program, vs);
        gl.attach_shader(program, fs);
        gl.bind_attrib_location(program, 0, "p");
        gl.link_program(program);
        gl.detach_shader(program, vs);
        gl.detach_shader(program, fs);
        gl.delete_shader(vs);
        gl.delete_shader(fs);
        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("halftone link: {log}"));
        }

        let vao = gl.create_vertex_array()?;
        gl.bind_vertex_array(Some(vao));
        let vbo = gl.create_buffer()?;
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        let verts: [f32; 6] = [-1.0, -1.0, 3.0, -1.0, -1.0, 3.0];
        let bytes: &[u8] =
            std::slice::from_raw_parts(verts.as_ptr() as *const u8, std::mem::size_of_val(&verts));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 8, 0);
        gl.bind_vertex_array(None);

        let u_res = gl.get_uniform_location(program, "uRes");
        let u_time = gl.get_uniform_location(program, "uTime");
        let u_mouse = gl.get_uniform_location(program, "uMouse");
        let u_hover = gl.get_uniform_location(program, "uHover");
        let u_intro = gl.get_uniform_location(program, "uIntro");
        let u_cell = gl.get_uniform_location(program, "uCell");
        let u_ground = gl.get_uniform_location(program, "uGround");
        let u_flow = gl.get_uniform_location(program, "uFlow");
        let u_hot = gl.get_uniform_location(program, "uHot");
        let u_scroll = gl.get_uniform_location(program, "uScroll");

        Ok(Self {
            program,
            vao,
            u_res,
            u_time,
            u_mouse,
            u_hover,
            u_intro,
            u_cell,
            u_ground,
            u_flow,
            u_hot,
            u_scroll,
        })
    }
}

pub struct HalftoneBg {
    gl_state: Arc<Mutex<Option<GlState>>>,
    ptr_x: f32,
    ptr_y: f32,
    hover: f32,
}

impl Default for HalftoneBg {
    fn default() -> Self {
        Self {
            gl_state: Arc::new(Mutex::new(None)),
            ptr_x: 0.0,
            ptr_y: 0.0,
            hover: 0.0,
        }
    }
}

impl HalftoneBg {
    pub fn paint(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        strength: f32,
        dot_px: f32,
    ) {
        let time = ui.input(|i| i.time) as f32;
        let ppp = ui.ctx().pixels_per_point();
        let hover_pos = ui.input(|i| i.pointer.latest_pos());
        let (tx, ty, thover) = if let Some(mp) = hover_pos {
            let h = rect.height().max(1.0);
            (
                (mp.x - rect.left() - rect.width() * 0.5) / h,
                (rect.height() * 0.5 - (mp.y - rect.top())) / h,
                1.0,
            )
        } else {
            (self.ptr_x, self.ptr_y, 0.0)
        };
        self.ptr_x += (tx - self.ptr_x) * 0.14;
        self.ptr_y += (ty - self.ptr_y) * 0.14;
        self.hover += (thover - self.hover) * 0.12;

        let intro_raw = ((time - 0.15) / 1.4).clamp(0.0, 1.0);
        let intro = 1.0 - (1.0 - intro_raw).powi(3);

        // Exact XSWARE colors: --cl-background: 4,10,13 and --cl-accent: 0,229,255
        let ground = [4.0 / 255.0_f32, 10.0 / 255.0, 13.0 / 255.0];
        let accent = [0.0_f32, 229.0 / 255.0, 1.0];
        let hot_src = [125.0 / 255.0_f32, 249.0 / 255.0, 1.0];
        let flow = [
            ground[0] + (accent[0] - ground[0]) * strength,
            ground[1] + (accent[1] - ground[1]) * strength,
            ground[2] + (accent[2] - ground[2]) * strength,
        ];
        let hot = [
            ground[0] + (hot_src[0] - ground[0]) * (strength * 0.9),
            ground[1] + (hot_src[1] - ground[1]) * (strength * 0.9),
            ground[2] + (hot_src[2] - ground[2]) * (strength * 0.9),
        ];

        let state = self.gl_state.clone();
        let u_time = time * 0.6 + 4.0;
        let u_mouse = [self.ptr_x, self.ptr_y];
        let u_hover = self.hover * 0.6;
        let u_cell = dot_px.max(3.0) * ppp;

        let callback = PaintCallback {
            rect,
            callback: Arc::new(egui_glow::CallbackFn::new(move |info, painter| {
                let gl = painter.gl();
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                if guard.is_none() {
                    if let Ok(s) = unsafe { GlState::new(gl) } {
                        *guard = Some(s);
                    }
                }
                let Some(s) = guard.as_ref() else {
                    return;
                };
                let vp = info.viewport_in_pixels();
                let res_w = vp.width_px.max(1) as f32;
                let res_h = vp.height_px.max(1) as f32;
                unsafe {
                    gl.use_program(Some(s.program));
                    gl.bind_vertex_array(Some(s.vao));
                    gl.uniform_2_f32(s.u_res.as_ref(), res_w, res_h);
                    gl.uniform_1_f32(s.u_time.as_ref(), u_time);
                    gl.uniform_2_f32(s.u_mouse.as_ref(), u_mouse[0], u_mouse[1]);
                    gl.uniform_1_f32(s.u_hover.as_ref(), u_hover);
                    gl.uniform_1_f32(s.u_intro.as_ref(), intro);
                    gl.uniform_1_f32(s.u_cell.as_ref(), u_cell);
                    gl.uniform_3_f32(s.u_ground.as_ref(), ground[0], ground[1], ground[2]);
                    gl.uniform_3_f32(s.u_flow.as_ref(), flow[0], flow[1], flow[2]);
                    gl.uniform_3_f32(s.u_hot.as_ref(), hot[0], hot[1], hot[2]);
                    gl.uniform_1_f32(s.u_scroll.as_ref(), 0.0);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                    gl.bind_vertex_array(None);
                    gl.use_program(None);
                }
            })),
        };
        ui.painter().add(callback);
    }
}
