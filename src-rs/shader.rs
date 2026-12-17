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
    u_scene: Option<glow::UniformLocation>,
    u_scene_uv: Option<glow::UniformLocation>,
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

// One static buffer contains two triangle strips. Repeating the end and
// start vertices between rows joins them without drawing a connecting face.
const BACKDROP: (usize, usize) = (32, 20);
const LANDSCAPE: (usize, usize) = (96, 64);
fn grid_len((cols, rows): (usize, usize)) -> i32 {
    (2 * (cols + 1) * rows + 2 * (rows - 1)) as i32
}
fn append_grid(vertices: &mut Vec<[f32; 2]>, (cols, rows): (usize, usize)) {
    let point = |x: usize, y: usize| {
        [
            2. * x as f32 / cols as f32 - 1.,
            2. * y as f32 / rows as f32 - 1.,
        ]
    };
    for y in 0..rows {
        if y > 0 {
            vertices.push(point(cols, y - 1));
            vertices.push(point(0, y + 1));
        }
        for x in 0..=cols {
            vertices.push(point(x, y + 1));
            vertices.push(point(x, y));
        }
    }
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

        let (attr, output, input, frag_output) = if is_new {
            (
                "in",
                "out",
                "in",
                "out vec4 f_color;\n#define OUTPUT_COLOR f_color\n",
            )
        } else {
            (
                "attribute",
                "varying",
                "varying",
                "#define OUTPUT_COLOR gl_FragColor\n",
            )
        };
        let vert_src = format!(
            "{decl}{precision}{attr} vec2 a_pos;\n{output} vec2 v_uv;\n{output} vec4 v_color;\n{}",
            include_str!("shader/backdrop.vert")
        );
        let frag_src = format!(
            "{decl}{precision}{input} vec2 v_uv;\n{input} vec4 v_color;\n{frag_output}{}",
            include_str!("shader/backdrop.frag")
        );

        unsafe {
            let program = compile_program(gl, &vert_src, &frag_src)?;
            let vao = gl
                .create_vertex_array()
                .map_err(|e| format!("VAO error: {e}"))?;
            let vbo = gl.create_buffer().map_err(|e| format!("VBO error: {e}"))?;

            let mut vertices =
                Vec::with_capacity((grid_len(BACKDROP) + grid_len(LANDSCAPE)) as usize);
            append_grid(&mut vertices, BACKDROP);
            append_grid(&mut vertices, LANDSCAPE);
            let byte_slice: &[u8] = std::slice::from_raw_parts(
                vertices.as_ptr() as *const u8,
                std::mem::size_of_val(vertices.as_slice()),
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
            let u_scene = gl.get_uniform_location(program, "u_scene");
            let u_scene_uv = gl.get_uniform_location(program, "u_scene_uv");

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
                u_scene,
                u_scene_uv,
            })
        }
    }

    pub fn paint(&self, gl: &glow::Context, u: &ShaderUniforms) {
        self.paint_internal(gl, u, None);
    }

    fn paint_internal(&self, gl: &glow::Context, u: &ShaderUniforms, scene: Option<SceneUniforms>) {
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

            if let Some(loc) = &self.u_scene {
                let (mode, amount) = scene.map_or((0.0, 0.0), |s| (s.mode, s.amount));
                gl.uniform_2_f32(Some(loc), mode, amount);
            }
            if let (Some(loc), Some(s)) = (&self.u_scene_uv, scene) {
                gl.uniform_4_f32(Some(loc), s.uv[0], s.uv[1], s.uv[2], s.uv[3]);
            }
            gl.bind_vertex_array(Some(self.vao));
            let (first, count) = if scene.is_some() {
                (grid_len(BACKDROP), grid_len(LANDSCAPE))
            } else {
                (0, grid_len(BACKDROP))
            };
            gl.draw_arrays(glow::TRIANGLE_STRIP, first, count);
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

#[derive(Clone, Copy)]
pub struct SceneUniforms {
    pub mode: f32,
    pub amount: f32,
    pub uv: [f32; 4],
}

pub fn make_scene_callback(
    rect: eframe::egui::Rect,
    shader: std::sync::Arc<std::sync::Mutex<Option<BackdropShader>>>,
    uniforms: ShaderUniforms,
    scene: SceneUniforms,
) -> eframe::egui::PaintCallback {
    eframe::egui::PaintCallback {
        rect,
        callback: std::sync::Arc::new(egui_glow::CallbackFn::new(move |_info, painter| {
            if let Ok(guard) = shader.lock() {
                if let Some(ref s) = *guard {
                    s.paint_internal(painter.gl(), &uniforms, Some(scene));
                }
            }
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_cover_the_viewport_once_without_row_seams() {
        for grid @ (cols, rows) in [BACKDROP, LANDSCAPE] {
            let mut vertices = Vec::new();
            append_grid(&mut vertices, grid);
            assert_eq!(vertices.len(), grid_len(grid) as usize);
            let mut area = 0_f64;
            let mut faces = 0;
            for triangle in vertices.windows(3) {
                let [a, b, c] = triangle else { unreachable!() };
                let twice = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
                if twice != 0. {
                    faces += 1;
                    area += f64::from(twice.abs()) * 0.5;
                }
            }
            assert_eq!(faces, 2 * cols * rows);
            assert!((area - 4.).abs() < 0.00001);
        }
    }
}
