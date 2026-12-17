//! Backdrop blur for floating egui frames, inserted before tessellation.
use eframe::{
    egui,
    egui_glow::{
        self,
        glow::{self, HasContext as _},
        ShaderVersion,
    },
};
use std::sync::{Arc, Mutex};

pub(super) struct Glass {
    renderer: Arc<Mutex<Option<Renderer>>>,
}

struct Renderer {
    program: glow::Program,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    textures: Vec<(i32, i32, glow::Texture)>,
    uniforms: [Option<glow::UniformLocation>; 4],
    mipmap: bool,
}

impl Glass {
    pub(super) fn new(gl: Option<&glow::Context>) -> Self {
        let renderer = gl.and_then(|gl| unsafe { Renderer::new(gl).ok() });
        Self {
            renderer: Arc::new(Mutex::new(renderer)),
        }
    }
    pub(super) fn destroy(&mut self, gl: &glow::Context) {
        if let Ok(mut r) = self.renderer.lock() {
            if let Some(r) = r.take() {
                unsafe {
                    r.destroy(gl);
                }
            }
        }
    }
    pub(super) fn available(&self) -> bool {
        self.renderer.lock().is_ok_and(|r| r.is_some())
    }
    pub(super) fn apply(&self, ctx: &egui::Context, opacity: f32) {
        let opacity = opacity.clamp(0.0, 1.0);
        if opacity >= 0.999 || !self.available() {
            return;
        }
        let layers = ctx.memory(|m| {
            m.layer_ids()
                .filter(|l| {
                    l.id != egui::Id::new("startup_overlay")
                        && matches!(l.order, egui::Order::Middle | egui::Order::Foreground)
                })
                .collect::<Vec<_>>()
        });
        ctx.graphics_mut(|graphics| {
            for layer in layers {
                let Some(list) = graphics.get_mut(layer) else {
                    continue;
                };
                // Frames are emitted as either a rect or [shadow, rect]. Only the first
                // eligible frame in an Area is its background; later rectangles are widgets.
                let index = list
                    .all_entries()
                    .enumerate()
                    .find_map(|(i, s)| find_frame(&s.shape).map(|_| i));
                if let Some(i) = index {
                    list.mutate_shape(egui::layers::ShapeIdx(i), |s| {
                        insert_blur(&mut s.shape, opacity, &self.renderer);
                    });
                }
            }
        });
    }
}

fn find_frame(shape: &egui::Shape) -> Option<&egui::epaint::RectShape> {
    match shape {
        egui::Shape::Rect(r)
            if r.fill.a() > 0
                && r.blur_width == 0.0
                && r.uv == egui::Rect::ZERO
                && r.rect.width() >= 40.0
                && r.rect.height() >= 24.0 =>
        {
            Some(r)
        }
        egui::Shape::Vec(v) => v.iter().find_map(find_frame),
        _ => None,
    }
}
fn insert_blur(
    shape: &mut egui::Shape,
    opacity: f32,
    renderer: &Arc<Mutex<Option<Renderer>>>,
) -> bool {
    match shape {
        egui::Shape::Rect(r) if find_frame(&egui::Shape::Rect(*r)).is_some() => {
            let original = *r;
            let rounding = original.rounding;
            let rect = original.rect;
            let renderer = renderer.clone();
            let cb = egui::PaintCallback {
                rect,
                callback: Arc::new(egui_glow::CallbackFn::new(move |info, painter| {
                    if let Ok(mut guard) = renderer.lock() {
                        if let Some(r) = guard.as_mut() {
                            unsafe {
                                r.paint(painter.gl(), info, rounding);
                            }
                        }
                    }
                })),
            };
            let mut tinted = original;
            tinted.fill = tinted.fill.gamma_multiply(opacity);
            *shape = egui::Shape::Vec(vec![egui::Shape::Callback(cb), egui::Shape::Rect(tinted)]);
            true
        }
        egui::Shape::Vec(v) => v.iter_mut().any(|s| insert_blur(s, opacity, renderer)),
        _ => false,
    }
}

impl Renderer {
    unsafe fn new(gl: &glow::Context) -> Result<Self, String> {
        // Copying a multisampled read buffer is invalid in GL. Keep original
        // opaque frames when the renderer cannot safely capture the backdrop.
        if gl.get_parameter_i32(glow::SAMPLES) > 1 {
            return Err("multisampled framebuffer".into());
        }
        let version = ShaderVersion::get(gl);
        let decl = version.version_declaration();
        let precision = if version.is_embedded() {
            "precision highp float;\n"
        } else {
            ""
        };
        let modern = version.is_new_shader_interface();
        let (attr, varying_out, varying_in, out_decl, out_name, sample) = if modern {
            ("in", "out", "in", "out vec4 color;", "color", "texture")
        } else {
            (
                "attribute",
                "varying",
                "varying",
                "",
                "gl_FragColor",
                "texture2D",
            )
        };
        // Downsample before taking the weighted taps. A five-pixel kernel on
        // the original image leaves large text legible through the glass.
        let blur = if modern {
            // Four bilinear taps from the 1/8 image. CLAMP_TO_EDGE handles the border.
            "vec2 step_uv = vec2(3.5) / source.zw;
             vec4 c = (textureLod(image, center + step_uv, 3.0)
                     + textureLod(image, center - step_uv, 3.0)
                     + textureLod(image, center + vec2(step_uv.x,-step_uv.y), 3.0)
                     + textureLod(image, center + vec2(-step_uv.x,step_uv.y), 3.0)) * 0.25;"
                .to_owned()
        } else {
            format!(
                "vec4 c = vec4(0.0);
                for(int y=-1;y<=1;y++) for(int x=-1;x<=1;x++) {{
                    vec2 delta=vec2(float(x),float(y));
                    float weight=(x == 0 ? 2.0 : 1.0)*(y == 0 ? 2.0 : 1.0);
                    c += {sample}(image, center + delta * 3.0/source.zw) * (weight / 16.0);
                }}"
            )
        };
        let vert = format!("{decl}{precision}{attr} vec2 a_pos; {varying_out} vec2 uv; void main() {{ uv=a_pos*0.5+0.5; gl_Position=vec4(a_pos,0.0,1.0); }}");
        let frag = format!("{decl}{precision}{varying_in} vec2 uv; {out_decl}\n\
            uniform sampler2D image; uniform vec4 source; uniform vec4 rect; uniform vec4 radii;\n\
            void main() {{ vec2 p=gl_FragCoord.xy; vec2 q=p-rect.xy;\n\
              float radius = q.y > rect.w*0.5 ? (q.x < rect.z*0.5 ? radii.x : radii.y) : (q.x < rect.z*0.5 ? radii.w : radii.z);\n\
              radius=min(radius,min(rect.z,rect.w)*0.5); vec2 d=abs(q-rect.zw*0.5)-(rect.zw*0.5-vec2(radius));\n\
              float mask=1.0-smoothstep(-1.0,1.0,length(max(d,0.0))+min(max(d.x,d.y),0.0)-radius);\n\
              vec2 center=(p-source.xy)/source.zw;\n\
              {blur}\n\
              {out_name}=c*mask; }}");
        let program = gl.create_program()?;
        let mut shaders = Vec::new();
        for (kind, source) in [(glow::VERTEX_SHADER, vert), (glow::FRAGMENT_SHADER, frag)] {
            let shader = match gl.create_shader(kind) {
                Ok(s) => s,
                Err(e) => {
                    for s in shaders {
                        gl.delete_shader(s);
                    }
                    gl.delete_program(program);
                    return Err(e);
                }
            };
            gl.shader_source(shader, &source);
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                let e = gl.get_shader_info_log(shader);
                gl.delete_shader(shader);
                for s in shaders {
                    gl.delete_shader(s);
                }
                gl.delete_program(program);
                return Err(e);
            }
            gl.attach_shader(program, shader);
            shaders.push(shader);
        }
        gl.link_program(program);
        for s in shaders {
            gl.delete_shader(s);
        }
        if !gl.get_program_link_status(program) {
            let e = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(e);
        }
        let vao = match gl.create_vertex_array() {
            Ok(v) => v,
            Err(e) => {
                gl.delete_program(program);
                return Err(e);
            }
        };
        let vbo = match gl.create_buffer() {
            Ok(v) => v,
            Err(e) => {
                gl.delete_vertex_array(vao);
                gl.delete_program(program);
                return Err(e);
            }
        };
        let texture = match gl.create_texture() {
            Ok(v) => v,
            Err(e) => {
                gl.delete_buffer(vbo);
                gl.delete_vertex_array(vao);
                gl.delete_program(program);
                return Err(e);
            }
        };
        let old_vao = gl.get_parameter_vertex_array(glow::VERTEX_ARRAY_BINDING);
        let old_buffer = gl.get_parameter_buffer(glow::ARRAY_BUFFER_BINDING);
        gl.bind_vertex_array(Some(vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        let vertices: [f32; 12] = [-1., -1., 1., -1., 1., 1., -1., -1., 1., 1., -1., 1.];
        gl.buffer_data_u8_slice(
            glow::ARRAY_BUFFER,
            std::slice::from_raw_parts(vertices.as_ptr().cast(), std::mem::size_of_val(&vertices)),
            glow::STATIC_DRAW,
        );
        if let Some(loc) = gl.get_attrib_location(program, "a_pos") {
            gl.enable_vertex_attrib_array(loc);
            gl.vertex_attrib_pointer_f32(loc, 2, glow::FLOAT, false, 8, 0);
        }
        gl.bind_vertex_array(old_vao);
        gl.bind_buffer(glow::ARRAY_BUFFER, old_buffer);
        Ok(Self {
            program,
            vao,
            vbo,
            textures: vec![(0, 0, texture)],
            uniforms: ["image", "source", "rect", "radii"]
                .map(|name| gl.get_uniform_location(program, name)),
            mipmap: modern,
        })
    }
    unsafe fn destroy(&self, gl: &glow::Context) {
        for &(_, _, texture) in &self.textures {
            gl.delete_texture(texture);
        }
        gl.delete_buffer(self.vbo);
        gl.delete_vertex_array(self.vao);
        gl.delete_program(self.program);
    }
    unsafe fn paint(
        &mut self,
        gl: &glow::Context,
        info: egui::PaintCallbackInfo,
        rounding: egui::Rounding,
    ) {
        let [w, h] = info.screen_size_px;
        if w == 0 || h == 0 {
            return;
        }
        let active = gl.get_parameter_i32(glow::ACTIVE_TEXTURE) as u32;
        gl.active_texture(glow::TEXTURE0);
        let old_texture = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
        let old_program = gl.get_parameter_program(glow::CURRENT_PROGRAM);
        let old_vao = gl.get_parameter_vertex_array(glow::VERTEX_ARRAY_BINDING);
        let blend = gl.is_enabled(glow::BLEND);
        let depth = gl.is_enabled(glow::DEPTH_TEST);
        let src_rgb = gl.get_parameter_i32(glow::BLEND_SRC_RGB) as u32;
        let dst_rgb = gl.get_parameter_i32(glow::BLEND_DST_RGB) as u32;
        let src_a = gl.get_parameter_i32(glow::BLEND_SRC_ALPHA) as u32;
        let dst_a = gl.get_parameter_i32(glow::BLEND_DST_ALPHA) as u32;
        let eq_rgb = gl.get_parameter_i32(glow::BLEND_EQUATION_RGB) as u32;
        let eq_a = gl.get_parameter_i32(glow::BLEND_EQUATION_ALPHA) as u32;
        let p = info.pixels_per_point;
        let r = info.viewport;
        let x = (r.min.x * p - 16.0).floor().max(0.0) as i32;
        let y = (h as f32 - r.max.y * p - 16.0).floor().max(0.0) as i32;
        let right = (r.max.x * p + 16.0).ceil().min(w as f32) as i32;
        let top = (h as f32 - r.min.y * p + 16.0).ceil().min(h as f32) as i32;
        let sw = (right - x).max(1);
        let sh = (top - y).max(1);
        // Reuse storage for each recently used frame size. Copying fresh pixels is
        // still required for every callback because earlier windows may overlap.
        let existing = self
            .textures
            .iter()
            .position(|&(tw, th, _)| tw == sw && th == sh);
        let (texture, allocate) = if let Some(i) = existing {
            let entry = self.textures.remove(i);
            self.textures.push(entry);
            (entry.2, false)
        } else {
            let texture = if self.textures.len() >= 3 || self.textures[0].0 == 0 {
                self.textures.remove(0).2
            } else {
                match gl.create_texture() {
                    Ok(texture) => texture,
                    Err(_) => {
                        gl.bind_texture(glow::TEXTURE_2D, old_texture);
                        gl.active_texture(active);
                        return;
                    }
                }
            };
            self.textures.push((sw, sh, texture));
            (texture, true)
        };
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        if allocate {
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                if self.mipmap {
                    glow::LINEAR_MIPMAP_NEAREST
                } else {
                    glow::LINEAR
                } as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            if self.mipmap {
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, 3);
            }
            gl.copy_tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA, x, y, sw, sh, 0);
        } else {
            gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, x, y, sw, sh);
        }
        if self.mipmap {
            gl.generate_mipmap(glow::TEXTURE_2D);
        }
        gl.use_program(Some(self.program));
        gl.bind_vertex_array(Some(self.vao));
        gl.enable(glow::BLEND);
        gl.disable(glow::DEPTH_TEST);
        gl.blend_equation(glow::FUNC_ADD);
        gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
        gl.uniform_1_i32(self.uniforms[0].as_ref(), 0);
        gl.uniform_4_f32(
            self.uniforms[1].as_ref(),
            x as f32,
            y as f32,
            sw as f32,
            sh as f32,
        );
        gl.uniform_4_f32(
            self.uniforms[2].as_ref(),
            r.min.x * p,
            h as f32 - r.max.y * p,
            r.width() * p,
            r.height() * p,
        );
        gl.uniform_4_f32(
            self.uniforms[3].as_ref(),
            rounding.nw * p,
            rounding.ne * p,
            rounding.se * p,
            rounding.sw * p,
        );
        gl.draw_arrays(glow::TRIANGLES, 0, 6);
        gl.bind_vertex_array(old_vao);
        gl.use_program(old_program);
        gl.bind_texture(glow::TEXTURE_2D, old_texture);
        gl.active_texture(active);
        gl.blend_equation_separate(eq_rgb, eq_a);
        gl.blend_func_separate(src_rgb, dst_rgb, src_a, dst_a);
        if !blend {
            gl.disable(glow::BLEND);
        }
        if depth {
            gl.enable(glow::DEPTH_TEST);
        }
    }
}
