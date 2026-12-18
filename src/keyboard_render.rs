// SPDX-License-Identifier: MIT OR Apache-2.0
//! Spatial panels drawn in the existing projection pass. Android supplies
//! glyph outlines; the app owns the panel geometry and colors.
use crate::deck::{self, Motion, Surface};
use crate::game_menu::{DisplayState, GameMenu, WIDTH, HEIGHT};
use crate::keyboard::{KeyLabel, Keyboard};
use android_activity::AndroidApp;
use anyhow::{Context, Result, bail, ensure};
use glam::Mat4;
use glow::HasContext;
use jni::{
    JNIEnv, JavaVM,
    objects::{JObject, JValue},
    sys,
};
use std::{cell::Cell, collections::HashMap, ffi::c_void, ptr, slice, time::Instant};

pub const PANEL_ASPECT: f32 = 2.75;
pub const HUD_ASPECT: f32 = 11.0;
const PANEL_HEIGHT: f32 = 480.0;
const PANEL_WIDTH: f32 = PANEL_HEIGHT * PANEL_ASPECT;
const CELL: i32 = 64;
const COLUMNS: i32 = 16;
const FONT_SIZE: f32 = 40.0;
const GLYPH_LEFT: f32 = 5.0;
const BASELINE: f32 = 48.0;
type Vertex = [f32; 10];
type Rect = [f32; 4];
type Color = [f32; 4];

#[derive(Clone, Copy, PartialEq, Eq)]
enum PanelRevision {
    Keyboard(u64),
    Games(u64),
    Hud(DisplayState),
    Welcome,
}

pub struct KeyboardRenderer {
    program: glow::Program,
    vao: glow::VertexArray,
    buffer: glow::Buffer,
    atlas: glow::Texture,
    mvp: glow::UniformLocation,
    hover: glow::UniformLocation,
    effects: glow::UniformLocation,
    motion: Motion,
    glyphs: HashMap<char, Glyph>,
    glyph_center_y: f32,
    // The model's ID describes the entire appearance, excluding hover.
    cached: Cell<Option<(PanelRevision, i32)>>,
}

#[derive(Clone, Copy)]
struct Glyph {
    uv: Rect,
    advance: f32,
}

impl KeyboardRenderer {
    pub fn new(gl: &glow::Context, app: &AndroidApp) -> Result<Self> {
        let mut pending = PendingGl {
            gl,
            program: None,
            vao: None,
            buffer: None,
            atlas: None,
        };
        // SAFETY: EGL is current, and android-activity owns the VM until
        // android_main returns. JavaVM::from_raw does not take VM ownership.
        unsafe {
            let vm = JavaVM::from_raw(app.vm_as_ptr().cast())?;
            let mut env = vm.get_env()?;
            let atlas = gl.create_texture().map_err(anyhow::Error::msg)?;
            pending.atlas = Some(atlas);
            let atlas_result = env.with_local_frame(12, |env| make_atlas(gl, atlas, env));
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_describe();
                let _ = env.exception_clear();
            }
            let (glyphs, glyph_center_y) =
                atlas_result.context("rasterize keyboard glyph atlas")?;
            let program = compile_program(gl)?;
            pending.program = Some(program);
            let vao = gl.create_vertex_array().map_err(anyhow::Error::msg)?;
            pending.vao = Some(vao);
            let buffer = gl.create_buffer().map_err(anyhow::Error::msg)?;
            pending.buffer = Some(buffer);
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
            for (location, components, offset) in [(0, 2, 0), (1, 2, 8), (2, 4, 16), (3, 2, 32)] {
                gl.enable_vertex_attrib_array(location);
                gl.vertex_attrib_pointer_f32(location, components, glow::FLOAT, false, 40, offset);
            }
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            let mvp = gl
                .get_uniform_location(program, "u_mvp")
                .context("keyboard MVP uniform")?;
            let hover = gl
                .get_uniform_location(program, "u_hover")
                .context("keyboard hover uniform")?;
            let effects = gl
                .get_uniform_location(program, "u_effects")
                .context("panel animation uniform")?;
            let sampler = gl
                .get_uniform_location(program, "u_glyphs")
                .context("keyboard atlas uniform")?;
            gl.use_program(Some(program));
            gl.uniform_1_i32(Some(&sampler), 0);
            gl.use_program(None);
            let error = gl.get_error();
            ensure!(
                error == glow::NO_ERROR,
                "keyboard GLES init failed: 0x{error:x}"
            );

            pending.program = None;
            pending.vao = None;
            pending.buffer = None;
            pending.atlas = None;
            Ok(Self {
                program,
                vao,
                buffer,
                atlas,
                mvp,
                hover,
                effects,
                motion: Motion::default(),
                glyphs,
                glyph_center_y,
                cached: Cell::new(None),
            })
        }
    }

    /// Update geometry once per layout change. Hover and head motion only
    /// update uniforms, and there is no bitmap upload after construction.
    pub fn prepare(&self, gl: &glow::Context, keyboard: &Keyboard) {
        let id = PanelRevision::Keyboard(keyboard.layout_revision());
        if self
            .cached
            .get()
            .is_some_and(|(cached_id, _)| id == cached_id)
        {
            return;
        }
        let mut vertices = Vec::with_capacity(1600);
        solid(
            &mut vertices,
            [0.0, 0.0, 1.0, 1.0],
            [0.010, 0.024, 0.041, 0.94],
            -1,
        );
        frame(
            &mut vertices,
            [0.004, 0.010, 0.992, 0.980],
            [0.09, 0.60, 0.74, 0.72],
        );
        solid(
            &mut vertices,
            [0.004, 0.010, 0.095, 0.008],
            [0.20, 0.82, 0.94, 1.0],
            -1,
        );
        solid(
            &mut vertices,
            [0.901, 0.982, 0.095, 0.008],
            [0.20, 0.82, 0.94, 1.0],
            -1,
        );
        self.text(
            &mut vertices,
            [0.02, 0.013, 0.96, 0.084],
            "NERVEFRAME / KEYBOARD",
            [0.50, 0.86, 0.93, 1.0],
        );

        for key in keyboard.keys() {
            let border = if key.active {
                [0.13, 0.75, 0.89, 1.0]
            } else {
                [0.055, 0.21, 0.28, 0.92]
            };
            let fill = if key.active {
                [0.025, 0.22, 0.31, 0.99]
            } else {
                [0.025, 0.050, 0.078, 0.99]
            };
            let index = key.index as i32;
            solid(&mut vertices, key.rect, border, index);
            let [x, y, w, h] = key.rect;
            let inset = [1.6 / PANEL_WIDTH, 1.6 / PANEL_HEIGHT];
            if w > inset[0] * 2.0 && h > inset[1] * 2.0 {
                solid(
                    &mut vertices,
                    [
                        x + inset[0],
                        y + inset[1],
                        w - inset[0] * 2.0,
                        h - inset[1] * 2.0,
                    ],
                    fill,
                    index,
                );
            }
            let mut utf8 = [0; 4];
            let label: &str = match key.label {
                KeyLabel::Char(ch) => ch.encode_utf8(&mut utf8),
                KeyLabel::Text(text) => text,
            };
            self.text(&mut vertices, key.rect, label, [0.83, 0.95, 1.0, 1.0]);
        }
        self.upload_geometry(gl, id, &vertices);
    }

    pub fn prepare_game_menu(&self, gl: &glow::Context, games: &GameMenu) {
        let id = PanelRevision::Games(games.revision);
        if self.cached.get().is_some_and(|(cached, _)| id == cached) { return; }
        let mut vertices = Vec::with_capacity(3200);
        deck::render(&mut Terminal { renderer: self, vertices: &mut vertices }, games);
        self.upload_geometry(gl, id, &vertices);
    }

    fn prepare_hud(&self, gl: &glow::Context, display: DisplayState, welcome: bool) {
        let id = if welcome { PanelRevision::Welcome } else { PanelRevision::Hud(display) };
        if self.cached.get().is_some_and(|(cached, _)| id == cached) { return; }
        let mut vertices = Vec::with_capacity(360);
        solid(&mut vertices, [0.,0.,1.,1.], [0.004,0.015,0.029,0.96], -1);
        solid(&mut vertices, [0.,0.,0.008,1.], [0.12,0.75,1.,1.], -1);
        let line = if welcome { "Меню    ·    Левый стик или левый щипок на 1 с".to_owned() }
            else { deck::telemetry(display) };
        self.label(&mut vertices, [0.025,0.,0.95,1.], &line,
            [0.78,0.94,1.,1.], [1100.,100.], 36., 0.5);
        self.upload_geometry(gl, id, &vertices);
    }

    /// The two eyes share one phase, sampled on the frame thread. All
    /// movement ends after entry/selection. Hit areas never move or resize.
    pub fn animate(&mut self, gl: &glow::Context, now: Instant, menu: Option<&GameMenu>,
                   keyboard: bool, desktop: Option<DisplayState>, selected: bool, reduced: bool) -> bool {
        let surface = self.motion.update(now, menu, keyboard, desktop, selected, reduced);
        if let Some(display) = desktop && matches!(surface, Surface::Welcome | Surface::Hud) {
            self.prepare_hud(gl, display, surface == Surface::Welcome);
            return true;
        }
        false
    }

    pub fn draw_hud(&self, gl: &glow::Context, mvp: Mat4) -> Result<()> {
        self.draw_cached(gl, mvp, -1)
    }

    fn upload_geometry(&self, gl: &glow::Context, id: PanelRevision, vertices: &[Vertex]) {
        // SAFETY: Vertex is a fixed, initialized f32 array with no padding.
        // EGL is current, and the buffer belongs to this renderer.
        unsafe {
            let bytes =
                slice::from_raw_parts(vertices.as_ptr().cast(), std::mem::size_of_val(vertices));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.buffer));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::DYNAMIC_DRAW);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
        self.cached.set(Some((id, vertices.len() as i32)));
    }

    pub fn draw(&self, gl: &glow::Context, mvp: Mat4, keyboard: &Keyboard) -> Result<()> {
        self.prepare(gl, keyboard);
        self.draw_cached(gl, mvp, keyboard.hovered().map_or(-1, |i| i as i32))
    }

    pub fn draw_game_menu(&self, gl: &glow::Context, mvp: Mat4, games: &GameMenu) -> Result<()> {
        self.prepare_game_menu(gl, games);
        self.draw_cached(gl, mvp, games.hovered().map_or(-1, |index| index as i32))
    }

    fn draw_cached(&self, gl: &glow::Context, mvp: Mat4, hover: i32) -> Result<()> {
        let (_, count) = self.cached.get().context("panel geometry unavailable")?;
        // SAFETY: The caller bound an acquired XR eye framebuffer. This pass
        // uses premultiplied blending and keeps depth testing against the scene.
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.depth_mask(false);
            gl.use_program(Some(self.program));
            gl.uniform_matrix_4_f32_slice(Some(&self.mvp), false, &mvp.to_cols_array());
            gl.uniform_1_i32(Some(&self.hover), hover);
            let [open, click, change, opacity] = self.motion.phase;
            gl.uniform_4_f32(Some(&self.effects), open, click, change, opacity);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.atlas));
            gl.bind_vertex_array(Some(self.vao));
            gl.draw_arrays(glow::TRIANGLES, 0, count);
            gl.bind_vertex_array(None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.use_program(None);
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
        }
        Ok(())
    }

    pub fn destroy(&self, gl: &glow::Context) {
        // SAFETY: Destruction occurs before the owning current EGL context.
        unsafe {
            gl.delete_texture(self.atlas);
            gl.delete_buffer(self.buffer);
            gl.delete_vertex_array(self.vao);
            gl.delete_program(self.program);
        }
    }

    fn glyph(&self, ch: char) -> &Glyph {
        self.glyphs.get(&ch).unwrap_or(&self.glyphs[&'?'])
    }

    fn text(&self, vertices: &mut Vec<Vertex>, rect: Rect, text: &str, color: Color) {
        let [x,y,w,h] = rect;
        self.label(vertices, [x + w * 0.11, y, w * 0.78, h], text, color,
            [PANEL_WIDTH,PANEL_HEIGHT], h * PANEL_HEIGHT * 0.56, 0.5);
    }

    fn label(&self, vertices: &mut Vec<Vertex>, rect: Rect, text: &str, color: Color,
             [width,height]: [f32;2], size: f32, align: f32) {
        let [x, y, w, h] = rect;
        let advance: f32 = text.chars().map(|ch| self.glyph(ch).advance).sum();
        if advance <= 0.0 {
            return;
        }
        let scale = (size / FONT_SIZE).min(w * width / advance);
        let x_scale = scale / width;
        let y_scale = scale / height;
        let mut pen_x = x + (w - advance * x_scale) * align;
        let top = y + h * 0.5 - self.glyph_center_y * y_scale;
        for ch in text.chars() {
            let glyph = self.glyph(ch);
            if ch != ' ' {
                quad(
                    vertices,
                    [
                        pen_x - GLYPH_LEFT * x_scale,
                        top,
                        CELL as f32 * x_scale,
                        CELL as f32 * y_scale,
                    ],
                    glyph.uv,
                    color,
                    1,
                    -1,
                );
            }
            pen_x += glyph.advance * x_scale;
        }
    }
}

struct Terminal<'a> {
    renderer: &'a KeyboardRenderer,
    vertices: &'a mut Vec<Vertex>,
}

impl deck::Canvas for Terminal<'_> {
    fn face(&mut self, corners: [deck::Point; 4], [r,g,b,a]: Color, key: i32) {
        for index in [0,1,2,0,2,3] {
            let [x,y] = corners[index];
            self.vertices.push([2.0 * x / WIDTH - 1.0, 1.0 - 2.0 * y / HEIGHT,
                0.,0.,r,g,b,a,0.,key as f32]);
        }
    }

    fn label(&mut self, [x,y,w,h]: Rect, text: &str, size: f32, align: f32, color: Color) {
        self.renderer.label(self.vertices, [x/WIDTH,y/HEIGHT,w/WIDTH,h/HEIGHT], text,
            color,[WIDTH,HEIGHT],size,align);
    }
}

struct PendingGl<'a> {
    gl: &'a glow::Context,
    program: Option<glow::Program>,
    vao: Option<glow::VertexArray>,
    buffer: Option<glow::Buffer>,
    atlas: Option<glow::Texture>,
}

impl Drop for PendingGl<'_> {
    fn drop(&mut self) {
        // SAFETY: Construction and cleanup run on the current EGL thread.
        unsafe {
            if let Some(value) = self.program {
                self.gl.delete_program(value);
            }
            if let Some(value) = self.vao {
                self.gl.delete_vertex_array(value);
            }
            if let Some(value) = self.buffer {
                self.gl.delete_buffer(value);
            }
            if let Some(value) = self.atlas {
                self.gl.delete_texture(value);
            }
        }
    }
}

fn frame(vertices: &mut Vec<Vertex>, [x, y, w, h]: Rect, color: Color) {
    let dx = 1.5 / PANEL_WIDTH;
    let dy = 1.5 / PANEL_HEIGHT;
    for rect in [
        [x, y, w, dy],
        [x, y + h - dy, w, dy],
        [x, y + dy, dx, h - 2.0 * dy],
        [x + w - dx, y + dy, dx, h - 2.0 * dy],
    ] {
        solid(vertices, rect, color, -1);
    }
}

fn solid(vertices: &mut Vec<Vertex>, rect: Rect, color: Color, key: i32) {
    quad(vertices, rect, [0.0; 4], color, 0, key);
}

fn quad(
    vertices: &mut Vec<Vertex>,
    [x, y, w, h]: Rect,
    [u, v, uw, vh]: Rect,
    [r, g, b, a]: Color,
    kind: i32,
    key: i32,
) {
    for (dx, dy) in [
        (0.0, 0.0),
        (0.0, 1.0),
        (1.0, 1.0),
        (0.0, 0.0),
        (1.0, 1.0),
        (1.0, 0.0),
    ] {
        vertices.push([
            (x + dx * w) * 2.0 - 1.0,
            1.0 - (y + dy * h) * 2.0,
            u + dx * uw,
            v + dy * vh,
            r,
            g,
            b,
            a,
            kind as f32,
            key as f32,
        ]);
    }
}

#[repr(C)]
#[derive(Default)]
struct BitmapInfo {
    width: u32,
    height: u32,
    stride: u32,
    format: i32,
    flags: u32,
}

#[link(name = "jnigraphics")]
unsafe extern "C" {
    fn AndroidBitmap_getInfo(
        env: *mut sys::JNIEnv,
        bitmap: sys::jobject,
        info: *mut BitmapInfo,
    ) -> i32;
    fn AndroidBitmap_lockPixels(
        env: *mut sys::JNIEnv,
        bitmap: sys::jobject,
        pixels: *mut *mut c_void,
    ) -> i32;
    fn AndroidBitmap_unlockPixels(env: *mut sys::JNIEnv, bitmap: sys::jobject) -> i32;
}

fn make_atlas(
    gl: &glow::Context,
    texture: glow::Texture,
    env: &mut JNIEnv<'_>,
) -> Result<(HashMap<char, Glyph>, f32)> {
    let characters: Vec<char> = (' '..='~')
        .chain('А'..='я')
        .chain("Ёё←↑↓→№€₽·«»".chars())
        .collect();
    let width = CELL * COLUMNS;
    let height = CELL * ((characters.len() as i32 + COLUMNS - 1) / COLUMNS);
    let config = env
        .get_static_field(
            "android/graphics/Bitmap$Config",
            "ALPHA_8",
            "Landroid/graphics/Bitmap$Config;",
        )?
        .l()?;
    let bitmap = env
        .call_static_method(
            "android/graphics/Bitmap",
            "createBitmap",
            "(IILandroid/graphics/Bitmap$Config;)Landroid/graphics/Bitmap;",
            &[
                JValue::Int(width),
                JValue::Int(height),
                JValue::Object(&config),
            ],
        )?
        .l()?;
    let canvas = env.new_object(
        "android/graphics/Canvas",
        "(Landroid/graphics/Bitmap;)V",
        &[JValue::Object(&bitmap)],
    )?;
    let paint = env.new_object("android/graphics/Paint", "(I)V", &[JValue::Int(1)])?;
    env.call_method(&paint, "setColor", "(I)V", &[JValue::Int(-1)])?;
    env.call_method(&paint, "setTextSize", "(F)V", &[JValue::Float(FONT_SIZE)])?;
    let metrics = env
        .call_method(
            &paint,
            "getFontMetrics",
            "()Landroid/graphics/Paint$FontMetrics;",
            &[],
        )?
        .l()?;
    let ascent = env.get_field(&metrics, "ascent", "F")?.f()?;
    let descent = env.get_field(&metrics, "descent", "F")?.f()?;
    let glyph_center_y = BASELINE + (ascent + descent) * 0.5;

    let mut glyphs = HashMap::with_capacity(characters.len());
    for (index, ch) in characters.into_iter().enumerate() {
        let x = (index as i32 % COLUMNS * CELL) as f32;
        let y = (index as i32 / COLUMNS * CELL) as f32;
        let mut utf8 = [0; 4];
        let text: &str = ch.encode_utf8(&mut utf8);
        let label = env.new_string(text)?;
        let advance = env
            .call_method(
                &paint,
                "measureText",
                "(Ljava/lang/String;)F",
                &[JValue::Object(&label)],
            )?
            .f()?;
        env.call_method(
            &canvas,
            "drawText",
            "(Ljava/lang/String;FFLandroid/graphics/Paint;)V",
            &[
                JValue::Object(&label),
                JValue::Float(x + GLYPH_LEFT),
                JValue::Float(y + BASELINE),
                JValue::Object(&paint),
            ],
        )?;
        env.delete_local_ref(label)?;
        glyphs.insert(
            ch,
            Glyph {
                uv: [
                    x / width as f32,
                    y / height as f32,
                    CELL as f32 / width as f32,
                    CELL as f32 / height as f32,
                ],
                advance,
            },
        );
    }
    upload_bitmap(gl, texture, env, &bitmap, width, height)?;
    Ok((glyphs, glyph_center_y))
}

fn upload_bitmap(
    gl: &glow::Context,
    texture: glow::Texture,
    env: &JNIEnv<'_>,
    bitmap: &JObject<'_>,
    width: i32,
    height: i32,
) -> Result<()> {
    // SAFETY: BitmapInfo uses the NDK layout; the Java reference is local
    // and remains alive for the lock, upload and unlock.
    unsafe {
        let mut info = BitmapInfo::default();
        let raw_env = env.get_native_interface();
        let raw_bitmap = bitmap.as_raw();
        ensure!(
            AndroidBitmap_getInfo(raw_env, raw_bitmap, &mut info) == 0,
            "keyboard bitmap metadata"
        );
        ensure!(
            info.width == width as u32
                && info.height == height as u32
                && info.format == 8
                && info.stride >= info.width
                && info.stride <= i32::MAX as u32,
            "unexpected keyboard bitmap format"
        );
        let byte_len = (info.stride as usize)
            .checked_mul(info.height as usize)
            .filter(|&len| len <= isize::MAX as usize)
            .context("keyboard bitmap byte length")?;
        let mut pixels = ptr::null_mut();
        ensure!(
            AndroidBitmap_lockPixels(raw_env, raw_bitmap, &mut pixels) == 0,
            "lock keyboard bitmap"
        );
        if pixels.is_null() {
            let _ = AndroidBitmap_unlockPixels(raw_env, raw_bitmap);
            bail!("keyboard bitmap has null pixels");
        }
        let source = slice::from_raw_parts(pixels.cast::<u8>(), byte_len);
        let old_alignment = gl.get_parameter_i32(glow::UNPACK_ALIGNMENT);
        let old_row_length = gl.get_parameter_i32(glow::UNPACK_ROW_LENGTH);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, info.stride as i32);
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::R8 as i32,
            width,
            height,
            0,
            glow::RED,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(source)),
        );
        gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, old_row_length);
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, old_alignment);
        let status = AndroidBitmap_unlockPixels(raw_env, raw_bitmap);
        for (name, value) in [
            (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
            (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
        }
        gl.bind_texture(glow::TEXTURE_2D, None);
        ensure!(status == 0, "unlock keyboard bitmap");
        let error = gl.get_error();
        ensure!(
            error == glow::NO_ERROR,
            "keyboard atlas upload failed: 0x{error:x}"
        );
    }
    Ok(())
}

fn compile_program(gl: &glow::Context) -> Result<glow::Program> {
    // SAFETY: All shader/program operations run on the current EGL context.
    unsafe {
        let program = gl.create_program().map_err(anyhow::Error::msg)?;
        let result = (|| {
            for (kind, source) in [
                (glow::VERTEX_SHADER, VERTEX),
                (glow::FRAGMENT_SHADER, FRAGMENT),
            ] {
                let shader = gl.create_shader(kind).map_err(anyhow::Error::msg)?;
                gl.shader_source(shader, source);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    let message = gl.get_shader_info_log(shader);
                    gl.delete_shader(shader);
                    bail!("keyboard shader compile: {message}");
                }
                gl.attach_shader(program, shader);
                gl.delete_shader(shader);
            }
            gl.link_program(program);
            ensure!(
                gl.get_program_link_status(program),
                "keyboard shader link: {}",
                gl.get_program_info_log(program)
            );
            Ok(program)
        })();
        if result.is_err() {
            gl.delete_program(program);
        }
        result
    }
}

const VERTEX: &str = r#"#version 300 es
precision highp float;
precision highp int;
layout(location=0) in vec2 a_position;
layout(location=1) in vec2 a_uv;
layout(location=2) in vec4 a_color;
layout(location=3) in vec2 a_kind_key;
uniform mat4 u_mvp;
out vec2 v_uv;
out vec4 v_color;
out vec2 v_panel;
flat out ivec2 v_kind_key;
void main() {
    gl_Position = u_mvp * vec4(a_position, 0.0, 1.0);
    v_panel = a_position;
    v_uv = a_uv;
    v_color = a_color;
    v_kind_key = ivec2(a_kind_key);
}
"#;

const FRAGMENT: &str = r#"#version 300 es
precision highp float;
precision highp int;
in vec2 v_uv;
in vec4 v_color;
in vec2 v_panel;
flat in ivec2 v_kind_key;
uniform sampler2D u_glyphs;
uniform int u_hover;
uniform vec4 u_effects;
out vec4 out_color;
void main() {
    float alpha = v_color.a;
    vec3 color = v_color.rgb;
    if (v_kind_key.x == 1) {
        alpha *= texture(u_glyphs, v_uv).r;
    } else if (u_hover >= 0 && v_kind_key.y == u_hover) {
        color = mix(color, vec3(0.045, 0.32, 0.48), 0.55 + 0.35 * u_effects.y);
        alpha = 1.0;
    }
    if (u_effects.x < 1.0) {
        // A single, brief diagonal sweep assembles the surface. Keep at
        // least part of the panel visible while a ray can interact with it.
        float progress = 1.0 - pow(1.0 - u_effects.x, 2.0);
        float distanceFromFront = 1.8 * progress - (v_panel.x * 0.5 + 0.5 - v_panel.y * 0.08 + 0.24);
        float mask = smoothstep(-0.2, 0.2, distanceFromFront);
        color += vec3(0.013, 0.08, 0.11) * (1.0 - smoothstep(0.0, 0.10, abs(distanceFromFront)));
        alpha *= 0.30 + 0.70 * mask;
    }
    // A connection change only lights the header. No continuous animation.
    if (u_effects.z > 0.0 && v_panel.y > 0.70 && v_panel.x > -0.07) {
        float streak = v_panel.x - 1.35 * (1.0 - u_effects.z) + 0.14;
        color += vec3(0.014, 0.12, 0.17) * (1.0 - smoothstep(0.0, 0.17, abs(streak)));
    }
    alpha *= u_effects.w;
    out_color = vec4(color * alpha, alpha);
}
"#;
