use eframe::egui_glow::{
    self,
    glow::{self, HasContext as _},
    ShaderVersion,
};

pub struct BackdropShader {
    program: glow::Program,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    u_res: Option<glow::UniformLocation>,
    u_time: Option<glow::UniformLocation>,
    u_bg: Option<glow::UniformLocation>,
    u_surface: Option<glow::UniformLocation>,
    u_accent: Option<glow::UniformLocation>,
    u_mouse: Option<glow::UniformLocation>,
    u_pulse: Option<glow::UniformLocation>,
    u_radius: Option<glow::UniformLocation>,
}

#[derive(Clone, Copy)]
pub struct ShaderUniforms {
    pub width: f32,
    pub height: f32,
    pub time: f32,
    pub bg: [f32; 3],
    pub surface: [f32; 3],
    pub accent: [f32; 3],
    pub mouse: [f32; 2],
    pub pulse: f32,
    pub radius: f32,
}

impl BackdropShader {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        let version = ShaderVersion::get(gl);
        let decl = version.version_declaration();
        let is_new = version.is_new_shader_interface();
        let precision = if version.is_embedded() {
            "precision highp float;\n"
        } else {
            ""
        };

        let vert_src = if is_new {
            format!(
                "{decl}{precision}\
                 in vec2 a_pos;\n\
                 out vec2 v_uv;\n\
                 void main() {{\n\
                     v_uv = a_pos * 0.5 + 0.5;\n\
                     v_uv.y = 1.0 - v_uv.y;\n\
                     gl_Position = vec4(a_pos, 0.0, 1.0);\n\
                 }}\n"
            )
        } else {
            format!(
                "{decl}{precision}\
                 attribute vec2 a_pos;\n\
                 varying vec2 v_uv;\n\
                 void main() {{\n\
                     v_uv = a_pos * 0.5 + 0.5;\n\
                     v_uv.y = 1.0 - v_uv.y;\n\
                     gl_Position = vec4(a_pos, 0.0, 1.0);\n\
                 }}\n"
            )
        };

        let frag_in = if is_new { "in" } else { "varying" };
        let frag_out_decl = if is_new { "out vec4 f_color;\n" } else { "" };
        let frag_out_var = if is_new { "f_color" } else { "gl_FragColor" };

        let frag_src = format!(
            "{decl}{precision}\
             {frag_in} vec2 v_uv;\n\
             {frag_out_decl}\
             uniform vec2 u_res;\n\
             uniform float u_time;\n\
             uniform vec3 u_bg;\n\
             uniform vec3 u_surface;\n\
             uniform vec3 u_accent;\n\
             uniform vec2 u_mouse;\n\
             uniform float u_pulse;\n\
             uniform float u_radius;\n\
             \n\
             float hash12(vec2 p) {{\n\
                 vec3 p3 = fract(vec3(p.xyx) * 0.1031);\n\
                 p3 += dot(p3, p3.yzx + 33.33);\n\
                 return fract((p3.x + p3.y) * p3.z);\n\
             }}\n\
             \n\
             float valueNoise(vec2 p) {{\n\
                 vec2 i = floor(p);\n\
                 vec2 f = fract(p);\n\
                 vec2 u = f * f * (3.0 - 2.0 * f);\n\
                 float a = hash12(i);\n\
                 float b = hash12(i + vec2(1.0, 0.0));\n\
                 float c = hash12(i + vec2(0.0, 1.0));\n\
                 float d = hash12(i + vec2(1.0, 1.0));\n\
                 return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);\n\
             }}\n\
             \n\
             float fbm(vec2 p) {{\n\
                 float v = 0.0;\n\
                 float a = 0.5;\n\
                 mat2 rot = mat2(0.8, -0.6, 0.6, 0.8);\n\
                 for (int i = 0; i < 4; i++) {{\n\
                     v += a * valueNoise(p);\n\
                     p = rot * p * 2.02;\n\
                     a *= 0.5;\n\
                 }}\n\
                 return v;\n\
             }}\n\
             \n\
             float sdRoundedBox(vec2 p, vec2 b, float r) {{\n\
                 vec2 q = abs(p) - b + r;\n\
                 return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;\n\
             }}\n\
             \n\
             void main() {{\n\
                 vec2 px = v_uv * u_res;\n\
                 vec2 half_res = u_res * 0.5;\n\
                 float dist = sdRoundedBox(px - half_res, half_res, u_radius);\n\
                 float alpha = 1.0 - smoothstep(-0.75, 0.75, dist);\n\
                 if (alpha <= 0.001) {{\n\
                     {frag_out_var} = vec4(0.0);\n\
                     return;\n\
                 }}\n\
                 \n\
                 float t = u_time * 0.22;\n\
                 vec2 aspect_uv = (v_uv - 0.5) * vec2(u_res.x / max(u_res.y, 1.0), 1.0);\n\
                 \n\
                 // Subtle drifting aurora/silk waves\n\
                 float n1 = fbm(aspect_uv * 2.6 + vec2(t * 0.45, -t * 0.30));\n\
                 float n2 = fbm(aspect_uv * 3.8 - vec2(t * 0.25, t * 0.40) + n1 * 0.8);\n\
                 float ribbon = smoothstep(0.32, 0.82, n2);\n\
                 \n\
                 // Soft ambient glow behind the top hero emblem\n\
                 float hero_dist = length((v_uv - vec2(0.5, 0.145)) * vec2(1.0, 1.35));\n\
                 float hero_glow = exp(-hero_dist * 5.2) * (0.20 + 0.14 * u_pulse);\n\
                 \n\
                 // Subtle cursor-following sheen\n\
                 float m_dist = length((v_uv - u_mouse) * vec2(1.0, u_res.y / max(u_res.x, 1.0)));\n\
                 float mouse_glow = exp(-m_dist * 4.5) * (0.05 + 0.08 * u_pulse);\n\
                 \n\
                 vec3 col = u_bg;\n\
                 col = mix(col, u_surface, ribbon * 0.42);\n\
                 col = mix(col, u_accent, ribbon * (0.065 + 0.05 * u_pulse) + hero_glow + mouse_glow);\n\
                 \n\
                 // Gentle edge vignette & dithering to prevent 8-bit banding\n\
                 float vig = smoothstep(0.0, 18.0, -dist);\n\
                 col *= mix(0.92, 1.0, vig);\n\
                 col += (hash12(px + fract(u_time) * 17.0) - 0.5) / 255.0;\n\
                 col = clamp(col, 0.0, 1.0);\n\
                 \n\
                 // Output premultiplied alpha for clean transparent corners\n\
                 {frag_out_var} = vec4(col * alpha, alpha);\n\
             }}\n"
        );

        unsafe {
            let program = compile_program(gl, &vert_src, &frag_src)?;
            let vao = gl
                .create_vertex_array()
                .map_err(|e| format!("VAO error: {e}"))?;
            let vbo = gl.create_buffer().map_err(|e| format!("VBO error: {e}"))?;

            let vertices: [f32; 12] = [
                -1.0, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0, 1.0,
            ];
            let byte_slice: &[u8] = std::slice::from_raw_parts(
                vertices.as_ptr() as *const u8,
                std::mem::size_of_val(&vertices),
            );

            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, byte_slice, glow::STATIC_DRAW);

            if let Some(loc) = gl.get_attrib_location(program, "a_pos") {
                gl.enable_vertex_attrib_array(loc);
                gl.vertex_attrib_pointer_f32(loc, 2, glow::FLOAT, false, 8, 0);
            }
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);

            let u_res = gl.get_uniform_location(program, "u_res");
            let u_time = gl.get_uniform_location(program, "u_time");
            let u_bg = gl.get_uniform_location(program, "u_bg");
            let u_surface = gl.get_uniform_location(program, "u_surface");
            let u_accent = gl.get_uniform_location(program, "u_accent");
            let u_mouse = gl.get_uniform_location(program, "u_mouse");
            let u_pulse = gl.get_uniform_location(program, "u_pulse");
            let u_radius = gl.get_uniform_location(program, "u_radius");

            Ok(Self {
                program,
                vao,
                vbo,
                u_res,
                u_time,
                u_bg,
                u_surface,
                u_accent,
                u_mouse,
                u_pulse,
                u_radius,
            })
        }
    }

    pub fn paint(&self, gl: &glow::Context, u: &ShaderUniforms) {
        unsafe {
            gl.use_program(Some(self.program));
            gl.disable(glow::DEPTH_TEST);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);

            if let Some(loc) = &self.u_res {
                gl.uniform_2_f32(Some(loc), u.width, u.height);
            }
            if let Some(loc) = &self.u_time {
                gl.uniform_1_f32(Some(loc), u.time);
            }
            if let Some(loc) = &self.u_bg {
                gl.uniform_3_f32(Some(loc), u.bg[0], u.bg[1], u.bg[2]);
            }
            if let Some(loc) = &self.u_surface {
                gl.uniform_3_f32(Some(loc), u.surface[0], u.surface[1], u.surface[2]);
            }
            if let Some(loc) = &self.u_accent {
                gl.uniform_3_f32(Some(loc), u.accent[0], u.accent[1], u.accent[2]);
            }
            if let Some(loc) = &self.u_mouse {
                gl.uniform_2_f32(Some(loc), u.mouse[0], u.mouse[1]);
            }
            if let Some(loc) = &self.u_pulse {
                gl.uniform_1_f32(Some(loc), u.pulse);
            }
            if let Some(loc) = &self.u_radius {
                gl.uniform_1_f32(Some(loc), u.radius);
            }

            gl.bind_vertex_array(Some(self.vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 6);
            gl.bind_vertex_array(None);
            gl.use_program(None);
        }
    }

    pub fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_program(self.program);
            gl.delete_vertex_array(self.vao);
            gl.delete_buffer(self.vbo);
        }
    }
}

unsafe fn compile_program(
    gl: &glow::Context,
    vert_src: &str,
    frag_src: &str,
) -> Result<glow::Program, String> {
    let vs = compile_shader(gl, glow::VERTEX_SHADER, vert_src)?;
    let fs = match compile_shader(gl, glow::FRAGMENT_SHADER, frag_src) {
        Ok(s) => s,
        Err(e) => {
            gl.delete_shader(vs);
            return Err(e);
        }
    };
    let prog = gl
        .create_program()
        .map_err(|e| format!("Program error: {e}"))?;
    gl.attach_shader(prog, vs);
    gl.attach_shader(prog, fs);
    gl.link_program(prog);
    gl.delete_shader(vs);
    gl.delete_shader(fs);
    if !gl.get_program_link_status(prog) {
        let log = gl.get_program_info_log(prog);
        gl.delete_program(prog);
        return Err(format!("Shader link error: {log}"));
    }
    Ok(prog)
}

unsafe fn compile_shader(gl: &glow::Context, kind: u32, src: &str) -> Result<glow::Shader, String> {
    let shader = gl
        .create_shader(kind)
        .map_err(|e| format!("Shader create error: {e}"))?;
    gl.shader_source(shader, src);
    gl.compile_shader(shader);
    if !gl.get_shader_compile_status(shader) {
        let log = gl.get_shader_info_log(shader);
        gl.delete_shader(shader);
        return Err(format!("Shader compile error: {log}"));
    }
    Ok(shader)
}

pub fn make_paint_callback(
    rect: eframe::egui::Rect,
    shader: std::sync::Arc<std::sync::Mutex<Option<BackdropShader>>>,
    uniforms: ShaderUniforms,
) -> eframe::egui::PaintCallback {
    eframe::egui::PaintCallback {
        rect,
        callback: std::sync::Arc::new(egui_glow::CallbackFn::new(move |_info, painter| {
            if let Ok(guard) = shader.lock() {
                if let Some(ref s) = *guard {
                    s.paint(painter.gl(), &uniforms);
                }
            }
        })),
    }
}
