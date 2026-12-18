// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::pcvr_video::LatchedFrame;
use anyhow::{Context, Result, bail, ensure};
use glow::HasContext;
use std::{
    cell::Cell,
    ffi::{CString, c_char, c_void},
    num::NonZeroU32,
    ptr,
};

const EXTERNAL_OES: u32 = 0x8D65;

// Small direct EGL binding: the OpenXR session receives this same display,
// config and context. A pbuffer keeps the context current independently of the
// Android window; eye textures are owned and presented by the XR runtime.
type EglHandle = *mut c_void;
#[link(name = "EGL")]
unsafe extern "C" {
    fn eglGetDisplay(native: EglHandle) -> EglHandle;
    fn eglInitialize(display: EglHandle, major: *mut i32, minor: *mut i32) -> u32;
    fn eglBindAPI(api: u32) -> u32;
    fn eglChooseConfig(
        display: EglHandle,
        attrs: *const i32,
        configs: *mut EglHandle,
        size: i32,
        count: *mut i32,
    ) -> u32;
    fn eglCreateContext(
        display: EglHandle,
        config: EglHandle,
        shared: EglHandle,
        attrs: *const i32,
    ) -> EglHandle;
    fn eglCreatePbufferSurface(
        display: EglHandle,
        config: EglHandle,
        attrs: *const i32,
    ) -> EglHandle;
    fn eglMakeCurrent(
        display: EglHandle,
        draw: EglHandle,
        read: EglHandle,
        context: EglHandle,
    ) -> u32;
    fn eglDestroySurface(display: EglHandle, surface: EglHandle) -> u32;
    fn eglDestroyContext(display: EglHandle, context: EglHandle) -> u32;
    fn eglTerminate(display: EglHandle) -> u32;
    fn eglGetError() -> i32;
    fn eglGetProcAddress(name: *const c_char) -> *const c_void;
}

pub(crate) struct Egl {
    pub display: EglHandle,
    pub config: EglHandle,
    pub context: EglHandle,
    surface: EglHandle,
}

impl Egl {
    pub(crate) fn new() -> Result<Self> {
        // SAFETY: These are EGL's documented sentinel values and terminated
        // attribute arrays. Every acquired EGL handle is kept on this thread.
        unsafe {
            let display = eglGetDisplay(ptr::null_mut());
            ensure!(
                !display.is_null(),
                "eglGetDisplay failed: {:x}",
                eglGetError()
            );
            let mut egl = Self {
                display,
                config: ptr::null_mut(),
                context: ptr::null_mut(),
                surface: ptr::null_mut(),
            };
            ensure!(
                eglInitialize(display, ptr::null_mut(), ptr::null_mut()) != 0,
                "eglInitialize failed: {:x}",
                eglGetError()
            );
            ensure!(
                eglBindAPI(0x30A0) != 0,
                "eglBindAPI GLES failed: {:x}",
                eglGetError()
            );
            let attributes = [
                0x3033, 0x0001, 0x3040, 0x0040, 0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3021, 8, 0x3038,
            ];
            let mut count = 0;
            ensure!(
                eglChooseConfig(display, attributes.as_ptr(), &mut egl.config, 1, &mut count) != 0
                    && count > 0,
                "no GLES3 pbuffer EGL config: {:x}",
                eglGetError()
            );
            egl.context = eglCreateContext(
                display,
                egl.config,
                ptr::null_mut(),
                [0x3098, 3, 0x3038].as_ptr(),
            );
            ensure!(
                !egl.context.is_null(),
                "eglCreateContext failed: {:x}",
                eglGetError()
            );
            egl.surface = eglCreatePbufferSurface(
                display,
                egl.config,
                [0x3057, 16, 0x3056, 16, 0x3038].as_ptr(),
            );
            ensure!(
                !egl.surface.is_null(),
                "eglCreatePbufferSurface failed: {:x}",
                eglGetError()
            );
            ensure!(
                eglMakeCurrent(display, egl.surface, egl.surface, egl.context) != 0,
                "eglMakeCurrent failed: {:x}",
                eglGetError()
            );
            crate::log_message(4, "EGL GLES3 pbuffer context current");
            Ok(egl)
        }
    }
}

impl Drop for Egl {
    fn drop(&mut self) {
        // SAFETY: Destruction runs on the creating thread after all XR and GL objects.
        unsafe {
            eglMakeCurrent(
                self.display,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            if !self.surface.is_null() {
                eglDestroySurface(self.display, self.surface);
            }
            if !self.context.is_null() {
                eglDestroyContext(self.display, self.context);
            }
            eglTerminate(self.display);
        }
    }
}

pub(crate) struct Renderer {
    pub gl: glow::Context,
    _gles: libloading::Library,
    framebuffer: Option<glow::Framebuffer>,
    vao: Option<glow::VertexArray>,
    vbo: Option<glow::Buffer>,
    program: Option<glow::Program>,
    uv_transform: Option<glow::UniformLocation>,
    eye: Option<glow::UniformLocation>,
    range: Option<glow::UniformLocation>,
    gamma: Option<glow::UniformLocation>,
    key_enabled: Option<glow::UniformLocation>,
    key_color: Option<glow::UniformLocation>,
    key_threshold: Option<glow::UniformLocation>,
    key_softness: Option<glow::UniformLocation>,
    srgb_write_control: bool,
    attachment_logged: Cell<bool>,
}

#[derive(Clone, Copy)]
pub(crate) struct VideoColor {
    pub full_range: bool,
    pub gamma: f32,
}

/// Matching uses SDR RGB after the decoder range correction, before gamma.
/// Threshold and softness measure Euclidean RGB distance divided by sqrt(3).
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ChromaKey {
    pub color: [f32; 3],
    pub threshold: f32,
    pub softness: f32,
}

impl Renderer {
    pub(crate) fn new(srgb: bool) -> Result<Self> {
        // GLES symbols and framebuffer access are restricted to the owner of
        // the current pbuffer context, which outlives this renderer.
        let gles =
            unsafe { libloading::Library::new("libGLESv3.so") }.context("load GLES library")?;
        let gl = unsafe {
            glow::Context::from_loader_function(|name| {
                let name = CString::new(name).expect("GL names have no NUL");
                let ptr = eglGetProcAddress(name.as_ptr());
                if !ptr.is_null() {
                    return ptr;
                }
                gles.get::<unsafe extern "C" fn()>(name.as_bytes_with_nul())
                    .map_or(ptr::null(), |symbol| *symbol as *const c_void)
            })
        };
        ensure!(
            gl.supported_extensions()
                .contains("GL_OES_EGL_image_external_essl3"),
            "runtime lacks GLES3 external image sampling"
        );
        let srgb_write_control = gl.supported_extensions().contains("GL_EXT_sRGB_write_control");
        let mut renderer = Self {
            gl,
            _gles: gles,
            framebuffer: None,
            vao: None,
            vbo: None,
            program: None,
            uv_transform: None,
            eye: None,
            range: None,
            gamma: None,
            key_enabled: None,
            key_color: None,
            key_threshold: None,
            key_softness: None,
            srgb_write_control,
            attachment_logged: Cell::new(false),
        };
        let gl = &renderer.gl;
        unsafe {
            renderer.framebuffer = Some(gl.create_framebuffer().map_err(anyhow::Error::msg)?);
            renderer.vao = Some(gl.create_vertex_array().map_err(anyhow::Error::msg)?);
            renderer.vbo = Some(gl.create_buffer().map_err(anyhow::Error::msg)?);
            let program = make_program(gl, FRAGMENT)?;
            renderer.program = Some(program);
            renderer.uv_transform = gl.get_uniform_location(program, "uv_transform");
            renderer.eye = gl.get_uniform_location(program, "eye");
            renderer.range = gl.get_uniform_location(program, "range_fix");
            renderer.gamma = gl.get_uniform_location(program, "encoding_gamma");
            renderer.key_enabled = gl.get_uniform_location(program, "key_enabled");
            renderer.key_color = gl.get_uniform_location(program, "key_color");
            renderer.key_threshold = gl.get_uniform_location(program, "key_threshold");
            renderer.key_softness = gl.get_uniform_location(program, "key_softness");
            gl.use_program(Some(program));
            gl.uniform_1_i32(gl.get_uniform_location(program, "image").as_ref(), 0);
            gl.uniform_1_i32(
                gl.get_uniform_location(program, "srgb_target").as_ref(),
                i32::from(srgb),
            );

            // Real vertex buffer, as required by the tested Adreno path.
            // UVs follow GL bottom-left; SurfaceTexture owns the crop/flip.
            let vertices: [f32; 24] = [
                -1.0, -1.0, 0.0, 0.0, 1.0, -1.0, 1.0, 0.0, 1.0, 1.0, 1.0, 1.0, -1.0, -1.0, 0.0,
                0.0, 1.0, 1.0, 1.0, 1.0, -1.0, 1.0, 0.0, 1.0,
            ];
            let bytes = std::slice::from_raw_parts(
                vertices.as_ptr().cast(),
                std::mem::size_of_val(&vertices),
            );
            gl.bind_vertex_array(renderer.vao);
            gl.bind_buffer(glow::ARRAY_BUFFER, renderer.vbo);
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
            for (attribute, offset) in [(0, 0), (1, 8)] {
                gl.enable_vertex_attrib_array(attribute);
                gl.vertex_attrib_pointer_f32(attribute, 2, glow::FLOAT, false, 16, offset);
            }
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.use_program(None);
        }
        crate::log_message(
            4,
            &format!("GLES {} renderer={}", gl.version().major, unsafe {
                gl.get_parameter_string(glow::RENDERER)
            }),
        );
        renderer.check_srgb_write();
        Ok(renderer)
    }

    fn check_srgb_write(&self) {
        let gl = &self.gl;
        // This constant-color probe runs once before streaming. Readback uses
        // only our own 1x1 texture, never a decoded video or runtime image.
        unsafe {
            let draw_fbo = NonZeroU32::new(gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING) as u32).map(glow::NativeFramebuffer);
            let read_fbo = NonZeroU32::new(gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING) as u32).map(glow::NativeFramebuffer);
            let texture = NonZeroU32::new(gl.get_parameter_i32(glow::TEXTURE_BINDING_2D) as u32).map(glow::NativeTexture);
            let program = NonZeroU32::new(gl.get_parameter_i32(glow::CURRENT_PROGRAM) as u32).map(glow::NativeProgram);
            let vao = NonZeroU32::new(gl.get_parameter_i32(glow::VERTEX_ARRAY_BINDING) as u32).map(glow::NativeVertexArray);
            let pack_buffer = NonZeroU32::new(gl.get_parameter_i32(glow::PIXEL_PACK_BUFFER_BINDING) as u32).map(glow::NativeBuffer);
            let color_mask = gl.get_parameter_bool_array::<4>(glow::COLOR_WRITEMASK);
            let mut viewport = [0; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut viewport);
            let capabilities = [glow::SCISSOR_TEST, glow::BLEND, glow::DEPTH_TEST,
                glow::CULL_FACE, glow::DITHER, glow::RASTERIZER_DISCARD, glow::STENCIL_TEST];
            let enabled = capabilities.map(|capability| gl.is_enabled(capability));
            let pack_parameters = [glow::PACK_ALIGNMENT, glow::PACK_ROW_LENGTH, glow::PACK_SKIP_ROWS, glow::PACK_SKIP_PIXELS];
            let pack_values = pack_parameters.map(|parameter| gl.get_parameter_i32(parameter));
            let srgb_initial = self.srgb_write_control.then(|| gl.is_enabled(glow::FRAMEBUFFER_SRGB));
            let error_before = gl.get_error();
            let mut probe_texture = None;
            let mut probe_fbo = None;
            let mut probe_program = None;
            let result = (|| -> Result<()> {
                let image = gl.create_texture().map_err(anyhow::Error::msg)?;
                probe_texture = Some(image);
                gl.bind_texture(glow::TEXTURE_2D, Some(image));
                gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::SRGB8_ALPHA8, 1, 1);
                let framebuffer = gl.create_framebuffer().map_err(anyhow::Error::msg)?;
                probe_fbo = Some(framebuffer);
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(image), 0);
                ensure!(gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE,
                    "sRGB probe framebuffer incomplete");
                let encoding = gl.get_framebuffer_attachment_parameter_i32(glow::FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0, glow::FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING);
                let shader = make_program(gl, SRGB_PROBE_FRAGMENT)?;
                probe_program = Some(shader);
                gl.use_program(Some(shader));
                gl.bind_vertex_array(self.vao);
                gl.viewport(0, 0, 1, 1);
                gl.color_mask(true, true, true, true);
                for capability in capabilities { gl.disable(capability); }
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
                for (parameter, value) in pack_parameters.into_iter().zip([1, 0, 0, 0]) {
                    gl.pixel_store_i32(parameter, value);
                }
                let mut before = [0_u8; 4];
                gl.draw_arrays(glow::TRIANGLES, 0, 6);
                gl.read_pixels(0, 0, 1, 1, glow::RGBA, glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(&mut before)));
                if self.srgb_write_control { gl.enable(glow::FRAMEBUFFER_SRGB); }
                let srgb_after = self.srgb_write_control.then(|| gl.is_enabled(glow::FRAMEBUFFER_SRGB));
                let mut after = [0_u8; 4];
                gl.draw_arrays(glow::TRIANGLES, 0, 6);
                gl.read_pixels(0, 0, 1, 1, glow::RGBA, glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(&mut after)));
                let error = gl.get_error();
                ensure!(error == glow::NO_ERROR, "sRGB probe GL error 0x{error:x}");
                crate::log_message(4, &format!(
                    "PCVR color_probe attachment=0x{encoding:x} srgb_control={} initial={srgb_initial:?} after_enable={srgb_after:?} before={before:?} after={after:?} expected_srgb=128 expected_linear=55 previous_error=0x{error_before:x}",
                    self.srgb_write_control));
                Ok(())
            })();
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, draw_fbo);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, read_fbo);
            gl.bind_texture(glow::TEXTURE_2D, texture);
            gl.use_program(program);
            gl.bind_vertex_array(vao);
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, pack_buffer);
            for (parameter, value) in pack_parameters.into_iter().zip(pack_values) {
                gl.pixel_store_i32(parameter, value);
            }
            gl.viewport(viewport[0], viewport[1], viewport[2], viewport[3]);
            gl.color_mask(color_mask[0], color_mask[1], color_mask[2], color_mask[3]);
            for (capability, enabled) in capabilities.into_iter().zip(enabled) {
                if enabled { gl.enable(capability); } else { gl.disable(capability); }
            }
            if srgb_initial == Some(false) { gl.disable(glow::FRAMEBUFFER_SRGB); }
            if let Some(program) = probe_program { gl.delete_program(program); }
            if let Some(framebuffer) = probe_fbo { gl.delete_framebuffer(framebuffer); }
            if let Some(texture) = probe_texture { gl.delete_texture(texture); }
            if let Err(error) = result {
                crate::log_message(5, &format!("PCVR color_probe=failed error={error:#}"));
            }
        }
    }

    pub(crate) fn draw(
        &self,
        image: u32,
        size: [u32; 2],
        eye: usize,
        video: Option<(LatchedFrame, VideoColor)>,
        standby: [f32; 3],
        key: Option<ChromaKey>,
    ) -> Result<()> {
        let target =
            glow::NativeTexture(NonZeroU32::new(image).context("invalid swapchain image")?);
        let gl = &self.gl;
        // The XR owner has acquired and waited on this swapchain image.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, self.framebuffer);
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(target),
                0,
            );
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if status != glow::FRAMEBUFFER_COMPLETE {
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                bail!("PCVR eye framebuffer incomplete: 0x{status:x}");
            }
            if !self.attachment_logged.replace(true) {
                let encoding = gl.get_framebuffer_attachment_parameter_i32(glow::FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0, glow::FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING);
                let initial = self.srgb_write_control.then(|| gl.is_enabled(glow::FRAMEBUFFER_SRGB));
                crate::log_message(4, &format!("PCVR color_target attachment=0x{encoding:x} srgb_control={} initial={initial:?}", self.srgb_write_control));
            }
            if self.srgb_write_control { gl.enable(glow::FRAMEBUFFER_SRGB); }
            gl.viewport(0, 0, size[0] as i32, size[1] as i32);
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            if let Some((frame, color)) = video {
                gl.use_program(self.program);
                gl.uniform_matrix_4_f32_slice(self.uv_transform.as_ref(), false, &frame.transform);
                gl.uniform_1_f32(self.eye.as_ref(), eye as f32);
                gl.uniform_1_i32(self.range.as_ref(), i32::from(color.full_range));
                gl.uniform_1_f32(self.gamma.as_ref(), color.gamma);
                gl.uniform_1_i32(self.key_enabled.as_ref(), i32::from(key.is_some()));
                if let Some(key) = key {
                    gl.uniform_3_f32(self.key_color.as_ref(), key.color[0], key.color[1], key.color[2]);
                    gl.uniform_1_f32(self.key_threshold.as_ref(), key.threshold);
                    gl.uniform_1_f32(self.key_softness.as_ref(), key.softness);
                }
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(EXTERNAL_OES, Some(frame.texture));
                gl.bind_vertex_array(self.vao);
                gl.draw_arrays(glow::TRIANGLES, 0, 6);
                gl.bind_vertex_array(None);
                gl.bind_texture(EXTERNAL_OES, None);
                gl.use_program(None);
            } else {
                if key.is_some() {
                    gl.clear_color(0.0, 0.0, 0.0, 0.0);
                } else {
                    gl.clear_color(standby[0], standby[1], standby[2], 1.0);
                }
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            // Match the tested Quest desktop path. Detaching the color image
            // here made Adreno crash in glFlush on the first standby frame.
            // The next draw replaces this attachment with its acquired image.
            gl.flush();
        }
        Ok(())
    }
}
impl Drop for Renderer {
    fn drop(&mut self) {
        // EGL is current on this thread and outlives these GL objects.
        unsafe {
            if let Some(value) = self.program.take() {
                self.gl.delete_program(value);
            }
            if let Some(value) = self.vbo.take() {
                self.gl.delete_buffer(value);
            }
            if let Some(value) = self.vao.take() {
                self.gl.delete_vertex_array(value);
            }
            if let Some(value) = self.framebuffer.take() {
                self.gl.delete_framebuffer(value);
            }
        }
    }
}

fn make_program(gl: &glow::Context, fragment: &str) -> Result<glow::Program> {
    unsafe {
        let program = gl.create_program().map_err(anyhow::Error::msg)?;
        let result = (|| {
            for (kind, source) in [
                (glow::VERTEX_SHADER, VERTEX),
                (glow::FRAGMENT_SHADER, fragment),
            ] {
                let shader = gl.create_shader(kind).map_err(anyhow::Error::msg)?;
                gl.shader_source(shader, source);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    let log = gl.get_shader_info_log(shader);
                    gl.delete_shader(shader);
                    bail!("PCVR shader compilation: {log}");
                }
                gl.attach_shader(program, shader);
                gl.delete_shader(shader);
            }
            gl.link_program(program);
            ensure!(
                gl.get_program_link_status(program),
                "PCVR shader link: {}",
                gl.get_program_info_log(program)
            );
            Ok(())
        })();
        if result.is_err() {
            gl.delete_program(program);
        }
        result.map(|()| program)
    }
}

const VERTEX: &str = r#"#version 300 es
layout(location=0) in vec2 position;
layout(location=1) in vec2 uv;
out vec2 stereo_uv;
uniform float eye;
uniform mat4 uv_transform;
void main() {
    // Select the eye in logical side-by-side coordinates before applying
    // the producer transform. It can include both a crop and a Y flip.
    stereo_uv = (uv_transform * vec4((uv.x + eye) * 0.5, uv.y, 0.0, 1.0)).xy;
    gl_Position = vec4(position, 0.0, 1.0);
}"#;

const SRGB_PROBE_FRAGMENT: &str = r#"#version 300 es
precision highp float;
out vec4 output_color;
void main() {
    output_color = vec4(0.21404114, 0.21404114, 0.21404114, 1.0);
}"#;

// The range workaround mirrors the color contract in ALVR 20.14.1
// graphics/resources/staging_fragment.glsl. GLES sRGB attachments encode
// linear values on write, so convert the sampled SDR colors before grading.
const FRAGMENT: &str = r#"#version 300 es
#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
uniform samplerExternalOES image;
uniform bool range_fix;
uniform bool srgb_target;
uniform float encoding_gamma;
uniform bool key_enabled;
uniform vec3 key_color;
uniform float key_threshold;
uniform float key_softness;
in vec2 stereo_uv;
out vec4 output_color;
void main() {
    vec3 color = texture(image, stereo_uv).rgb;
    if (range_fix) {
        color = vec3(16.0 / 255.0) + color * (219.0 / 255.0);
    }
    color = clamp(color, 0.0, 1.0);
    float alpha = 1.0;
    if (key_enabled) {
        float distance = length(color - key_color) / sqrt(3.0);
        alpha = smoothstep(key_threshold, key_threshold + max(key_softness, 0.0001), distance);
    }
    vec3 linear_color = mix(pow((color + 0.055) / 1.055, vec3(2.4)),
        color / 12.92, lessThanEqual(color, vec3(0.04045)));
    linear_color = pow(linear_color, vec3(encoding_gamma));
    if (!srgb_target) {
        linear_color = mix(1.055 * pow(linear_color, vec3(1.0 / 2.4)) - 0.055,
            12.92 * linear_color, lessThanEqual(linear_color, vec3(0.0031308)));
    }
    output_color = vec4(linear_color * alpha, alpha);
}"#;
