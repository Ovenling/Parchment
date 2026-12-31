//! Displace the static shore and sky grids in a vertex shader. Only the clock,
//! illumination and viewport uniforms change as a scene plays. Textures stay
//! owned by egui so the overlay samples exactly the painting underneath it.
use super::{
    Region, Theme,
    surface::{Grid, Point, Surface},
};
use eframe::{
    egui::{PaintCallback, PaintCallbackInfo, Painter, Rect, TextureId},
    egui_glow::CallbackFn,
    glow::{self, HasContext as _},
};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{Arc, Weak},
};

#[derive(Default)]
enum State {
    #[default]
    Cold,
    Ready(Renderer),
    Unsupported,
}

// eframe runs the native UI, paint callbacks and shutdown on the render
// thread. The GL resources outlive individual workspaces and memory resets.
thread_local! {
    static SCENE: RefCell<State> = const { RefCell::new(State::Cold) };
}

pub(crate) fn shutdown_renderer(gl: Option<&glow::Context>) {
    if let State::Ready(mut renderer) = SCENE.take()
        && let Some(gl) = gl
        && std::ptr::eq(renderer.context.as_ptr(), gl)
    {
        renderer.destroy(gl);
    }
}

pub(super) fn active() -> bool {
    SCENE.with_borrow(|state| matches!(state, State::Ready(_)))
}

impl State {
    fn prepare(&mut self, gl: &Arc<glow::Context>) {
        match self {
            Self::Ready(renderer) if std::ptr::eq(renderer.context.as_ptr(), gl.as_ref()) => return,
            Self::Unsupported => return,
            _ => {}
        }
        *self = match Renderer::new(gl) {
            Ok(renderer) => Self::Ready(renderer),
            Err(message) => {
                eprintln!("Parchment will use CPU scene animation: {message}");
                Self::Unsupported
            }
        };
    }
}

pub(super) fn paint(
    painter: &Painter,
    surface: Surface,
    grid: &Arc<Grid>,
    rect: Rect,
    texture: TextureId,
    uniforms: [f32; 4],
) -> bool {
    let Some(ready) = SCENE.with_borrow(|state| match state {
        State::Cold => Some(false),
        State::Unsupported => None,
        State::Ready(_) => Some(true),
    }) else {
        return false;
    };
    let grid = grid.clone();
    painter.add(PaintCallback {
        rect,
        callback: Arc::new(CallbackFn::new(move |info, painter| {
            SCENE.with_borrow_mut(|state| {
                let gl = painter.gl();
                state.prepare(gl);
                // The CPU paints the first frame while the renderer is probed.
                if ready
                    && let State::Ready(renderer) = state
                    && let Some(texture) = painter.texture(texture)
                    && let Err(message) = renderer.draw(gl, surface, &grid, texture, info, uniforms)
                {
                    eprintln!("Parchment will use CPU scene animation: {message}");
                    renderer.destroy(gl);
                    *state = State::Unsupported;
                }
            });
        })),
    });
    ready
}

#[test]
fn shutdown_allows_a_new_window_to_probe_its_own_context() {
    SCENE.set(State::Unsupported);
    shutdown_renderer(None);
    assert!(SCENE.with_borrow(|state| matches!(state, State::Cold)));
}

struct Renderer {
    context: Weak<glow::Context>,
    program: glow::Program,
    transform: Option<glow::UniformLocation>,
    frame: Option<glow::UniformLocation>,
    mode: Option<glow::UniformLocation>,
    meshes: HashMap<Surface, Buffers>,
}

impl Renderer {
    fn new(gl: &Arc<glow::Context>) -> Result<Self, String> {
        let version = gl.version();
        let header = if version.is_embedded && version.major >= 3 {
            "#version 300 es\nprecision highp float;\n"
        } else if !version.is_embedded && (version.major, version.minor) >= (3, 3) {
            "#version 330 core\n"
        } else {
            return Err("requires OpenGL 3.3 or OpenGL ES 3".into());
        };
        // SAFETY: the render callback runs with the painter's context current.
        // Delete all partial objects if shader compilation or linking fails.
        unsafe {
            let program = gl.create_program()?;
            let link = || -> Result<(), String> {
                for (kind, source) in [
                    (glow::VERTEX_SHADER, include_str!("surface.vert")),
                    (glow::FRAGMENT_SHADER, include_str!("surface.frag")),
                ] {
                    let shader = gl.create_shader(kind)?;
                    gl.shader_source(shader, &format!("{header}{source}"));
                    gl.compile_shader(shader);
                    if !gl.get_shader_compile_status(shader) {
                        let log = gl.get_shader_info_log(shader);
                        gl.delete_shader(shader);
                        return Err(log);
                    }
                    gl.attach_shader(program, shader);
                    gl.delete_shader(shader);
                }
                gl.link_program(program);
                if !gl.get_program_link_status(program) {
                    return Err(gl.get_program_info_log(program));
                }
                Ok(())
            };
            if let Err(e) = link() {
                gl.delete_program(program);
                return Err(e);
            }
            Ok(Self {
                context: Arc::downgrade(gl),
                program,
                transform: gl.get_uniform_location(program, "u_transform"),
                frame: gl.get_uniform_location(program, "u_frame"),
                mode: gl.get_uniform_location(program, "u_mode"),
                meshes: HashMap::new(),
            })
        }
    }

    fn draw(
        &mut self,
        gl: &glow::Context,
        surface: Surface,
        grid: &Grid,
        texture: glow::Texture,
        info: PaintCallbackInfo,
        uniforms: [f32; 4],
    ) -> Result<(), String> {
        // The set of surfaces is finite, independent of the number of tabs,
        // animation ticks or window sizes.
        if let std::collections::hash_map::Entry::Vacant(slot) = self.meshes.entry(surface) {
            slot.insert(Buffers::upload(gl, grid)?);
        }
        let mesh = &self.meshes[&surface];
        let [w, h] = info.screen_size_px;
        let panel = info.viewport;
        let sx = 2. * info.pixels_per_point / w as f32;
        let sy = -2. * info.pixels_per_point / h as f32;
        let mode = match surface {
            Surface::Sky(Region::Ai) => 1.,
            Surface::Sky(_) => 0.,
            Surface::Water(Theme::Lagoon, _) => 4.,
            Surface::Water(Theme::Aurora, _) => 3.,
            Surface::Water(_, _) => 2.,
        };
        // SAFETY: all handles belong to the active renderer. The callback
        // viewport is clamped to the screen, but artwork can extend beyond it.
        // Use the unclamped transform and keep egui's scissor and blend mode.
        // egui_glow rebinds its viewport, program and VAO after the callback.
        unsafe {
            gl.viewport(0, 0, w as i32, h as i32);
            gl.use_program(Some(self.program));
            gl.uniform_4_f32(
                self.transform.as_ref(),
                panel.left() * sx - 1.,
                panel.top() * sy + 1.,
                panel.width() * sx,
                panel.height() * sy,
            );
            gl.uniform_4_f32_slice(self.frame.as_ref(), &uniforms);
            gl.uniform_2_f32(self.mode.as_ref(), mode, panel.aspect_ratio());
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.bind_vertex_array(Some(mesh.vao));
            gl.draw_elements(glow::TRIANGLES, mesh.count, glow::UNSIGNED_INT, 0);
            gl.bind_vertex_array(None);
        }
        Ok(())
    }

    fn destroy(&mut self, gl: &glow::Context) {
        for (_, mesh) in self.meshes.drain() {
            mesh.destroy(gl);
        }
        // SAFETY: integration shutdown or failed draw on the owning GL thread.
        unsafe {
            gl.delete_program(self.program);
        }
    }
}

struct Buffers {
    vao: glow::VertexArray,
    points: glow::Buffer,
    indices: glow::Buffer,
    count: i32,
}

impl Buffers {
    fn upload(gl: &glow::Context, grid: &Grid) -> Result<Self, String> {
        // SAFETY: only the current GL thread creates these resources. Points
        // and indices are initialized, contiguous arrays of f32 and u32, with
        // no padding. GL copies the bytes before returning.
        unsafe {
            let vao = gl.create_vertex_array()?;
            let points = gl
                .create_buffer()
                .inspect_err(|_| gl.delete_vertex_array(vao))?;
            let indices = gl.create_buffer().inspect_err(|_| {
                gl.delete_buffer(points);
                gl.delete_vertex_array(vao);
            })?;
            let mesh = Buffers {
                vao,
                points,
                indices,
                count: grid.indices.len() as i32,
            };
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(points));
            let data = std::slice::from_raw_parts(
                grid.points.as_ptr().cast(),
                size_of_val(grid.points.as_slice()),
            );
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, data, glow::STATIC_DRAW);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(indices));
            let data = std::slice::from_raw_parts(
                grid.indices.as_ptr().cast(),
                size_of_val(grid.indices.as_slice()),
            );
            gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, data, glow::STATIC_DRAW);
            for slot in 0..2 {
                gl.enable_vertex_attrib_array(slot);
                gl.vertex_attrib_pointer_f32(
                    slot,
                    4,
                    glow::FLOAT,
                    false,
                    size_of::<Point>() as i32,
                    (slot * 16) as i32,
                );
            }
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            let error = gl.get_error();
            if error != glow::NO_ERROR {
                mesh.destroy(gl);
                return Err(format!("cannot upload surface geometry ({error:#x})"));
            }
            Ok(mesh)
        }
    }

    fn destroy(self, gl: &glow::Context) {
        // SAFETY: handles were created together on this context in upload.
        unsafe {
            gl.delete_vertex_array(self.vao);
            gl.delete_buffer(self.points);
            gl.delete_buffer(self.indices);
        }
    }
}
