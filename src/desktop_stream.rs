// SPDX-License-Identifier: MIT OR Apache-2.0
//! Bounded JPEG preview receiver and a world-space GLES desktop screen.

use anyhow::{Context, Result, bail, ensure};
use glam::Mat4;
use glow::HasContext;
use jpeg_decoder::{Decoder, PixelFormat};
use openstreamxr_protocol::{FrameHeader, MAX_HEIGHT, MAX_WIDTH, StreamConfig, parse_token_hex, write_auth};
use std::{
    fs::File,
    io::{self, Cursor, Read},
    net::{Shutdown, SocketAddr, TcpStream},
    path::PathBuf,
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    thread,
    time::{Duration, Instant},
};

const MAX_CONFIG_BYTES: u64 = 4096;
const SOCKET_POLL: Duration = Duration::from_millis(250);
const INACTIVITY_TIMEOUT: Duration = Duration::from_secs(5);
const LIVE_FRAME_AGE: Duration = Duration::from_secs(2);

pub struct DecodedFrame {
    pub sequence: u64,
    generation: u64,
    pub width: u32,
    pub height: u32,
    rgb: Vec<u8>,
    received_at: Instant,
    decode_time: Duration,
}

fn log(message: &str) { super::log_message(4, message); }
fn log_frame(sequence: u64) -> bool { sequence <= 3 || sequence % 30 == 0 }

/// The producer replaces this single slot; it never queues decoded frames.
pub struct DesktopReceiver {
    latest: Arc<Mutex<Option<DecodedFrame>>>,
    stop: Arc<AtomicBool>,
    socket: Arc<Mutex<Option<TcpStream>>>,
}

impl DesktopReceiver {
    pub fn start(config_path: PathBuf) -> io::Result<Self> {
        let receiver = Self {
            latest: Arc::new(Mutex::new(None)),
            stop: Arc::new(AtomicBool::new(false)),
            socket: Arc::new(Mutex::new(None)),
        };
        let latest = receiver.latest.clone();
        let stop = receiver.stop.clone();
        let socket = receiver.socket.clone();
        // File reads, sockets and JPEG decoding all run outside the XR thread.
        thread::Builder::new().name("desktop-receiver".into()).spawn(move || {
            if let Err(error) = receive_worker(config_path, &latest, &stop, &socket) {
                log(&format!("desktop_config=invalid error={error:#} fallback=cube"));
            }
            log("desktop_receiver=stopped");
        })?;
        Ok(receiver)
    }

    /// A busy producer is skipped rather than blocking frame presentation.
    pub fn take_latest(&self) -> Option<DecodedFrame> {
        self.latest.try_lock().ok()?.take()
    }
}

impl Drop for DesktopReceiver {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(mut socket) = self.socket.try_lock() {
            if let Some(stream) = socket.take() { let _ = stream.shutdown(Shutdown::Both); }
        }
        // No join on the XR thread. A connection attempt is bounded to 1s;
        // established socket reads wake at least every SOCKET_POLL interval.
    }
}

fn receive_worker(
    config_path: PathBuf,
    latest: &Arc<Mutex<Option<DecodedFrame>>>,
    stop: &Arc<AtomicBool>,
    socket: &Arc<Mutex<Option<TcpStream>>>,
) -> Result<()> {
    let file = match File::open(config_path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            log("desktop_config=missing fallback=cube");
            return Ok(());
        }
        Err(error) => return Err(error).context("reading desktop session configuration"),
    };
    ensure!(file.metadata()?.len() <= MAX_CONFIG_BYTES, "desktop configuration exceeds 4096 bytes");
    let mut config_bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1).read_to_end(&mut config_bytes)?;
    ensure!(config_bytes.len() as u64 <= MAX_CONFIG_BYTES, "desktop configuration exceeds 4096 bytes");
    let config: StreamConfig = serde_json::from_slice(&config_bytes).context("invalid desktop session JSON")?;
    let token = parse_token_hex(&config.token_hex).context("invalid desktop session token format")?;
    let endpoint: SocketAddr = config.endpoint.parse().context("endpoint must be numeric IP:port")?;
    ensure!(endpoint.port() != 0 && !endpoint.ip().is_unspecified(), "invalid desktop endpoint");
    // Never log the configuration contents or authentication token.
    log("desktop_config=loaded");
    let mut generation = 0_u64;
    while !stop.load(Ordering::Relaxed) {
        log("desktop_connecting");
        let connection = TcpStream::connect_timeout(&endpoint, Duration::from_secs(1));
        match connection {
            Ok(mut stream) => {
                stream.set_read_timeout(Some(SOCKET_POLL))?;
                stream.set_write_timeout(Some(SOCKET_POLL))?;
                stream.set_nodelay(true)?;
                if let Ok(mut current) = socket.lock() { *current = Some(stream.try_clone()?); }
                generation = generation.wrapping_add(1);
                let result = (|| -> Result<()> {
                    write_auth(&mut stream, &token)?;
                    log("desktop_connected");
                    let mut reader = CancellableReader { stream, stop: stop.clone(), last_progress: Instant::now() };
                    receive_frames(&mut reader, generation, latest, stop)
                })();
                if let Ok(mut current) = socket.lock() { *current = None; }
                if let Err(error) = result {
                    if !stop.load(Ordering::Relaxed) { log(&format!("desktop_disconnected error={error:#}")); }
                }
            }
            Err(error) => {
                if !stop.load(Ordering::Relaxed) { log(&format!("desktop_disconnected error={error}")); }
            }
        }
        // Retry after 1s, checking cancellation every 50ms.
        for _ in 0..20 {
            if stop.load(Ordering::Relaxed) { return Ok(()); }
            thread::sleep(Duration::from_millis(50));
        }
    }
    Ok(())
}

struct CancellableReader { stream: TcpStream, stop: Arc<AtomicBool>, last_progress: Instant }

impl Read for CancellableReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() { return Ok(0); }
        loop {
            if self.stop.load(Ordering::Relaxed) {
                // read_exact retries Interrupted; use a terminal error so it
                // also stops promptly when Drop cancels a partial frame.
                return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "desktop receiver stopped"));
            }
            if self.last_progress.elapsed() >= INACTIVITY_TIMEOUT {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "desktop stream inactive for 5s"));
            }
            match self.stream.read(buffer) {
                Ok(count) => {
                    if count > 0 { self.last_progress = Instant::now(); }
                    return Ok(count);
                }
                Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
                Err(error) => return Err(error),
            }
        }
    }
}

fn receive_frames(
    reader: &mut impl Read,
    generation: u64,
    latest: &Arc<Mutex<Option<DecodedFrame>>>,
    stop: &Arc<AtomicBool>,
) -> Result<()> {
    let mut previous_sequence = None;
    while !stop.load(Ordering::Relaxed) {
        // The shared parser rejects oversized payloads/dimensions before the
        // payload allocation. JPEG metadata is independently checked below.
        let header = FrameHeader::read_from(reader)?;
        if let Some(previous) = previous_sequence {
            ensure!(header.sequence > previous, "non-increasing desktop frame sequence");
        }
        previous_sequence = Some(header.sequence);
        let mut payload = vec![0_u8; header.payload_len as usize];
        reader.read_exact(&mut payload)?;
        let received_at = Instant::now();
        if log_frame(header.sequence) {
            log(&format!("desktop_received seq={} bytes={} size={}x{}", header.sequence,
                header.payload_len, header.width, header.height));
        }
        let frame = decode_frame(header, &payload, generation, received_at)?;
        if log_frame(frame.sequence) {
            log(&format!("desktop_decoded seq={} size={}x{} decode_ms={}", frame.sequence,
                frame.width, frame.height, frame.decode_time.as_millis()));
        }
        if stop.load(Ordering::Relaxed) { break; }
        if let Ok(mut slot) = latest.lock() { *slot = Some(frame); }
    }
    Ok(())
}

fn decode_frame(header: FrameHeader, payload: &[u8], generation: u64, received_at: Instant) -> Result<DecodedFrame> {
    header.validate()?;
    let start = Instant::now();
    let mut decoder = Decoder::new(Cursor::new(payload));
    decoder.set_max_decoding_buffer_size(MAX_WIDTH as usize * MAX_HEIGHT as usize * 4);
    decoder.read_info().context("JPEG metadata")?;
    let info = decoder.info().context("JPEG has no image metadata")?;
    ensure!(info.width > 0 && info.height > 0 && u32::from(info.width) <= MAX_WIDTH
            && u32::from(info.height) <= MAX_HEIGHT, "JPEG metadata dimensions exceed protocol bounds");
    ensure!(u32::from(info.width) == header.width && u32::from(info.height) == header.height,
            "JPEG dimensions differ from validated frame header");
    ensure!(matches!(info.pixel_format, PixelFormat::RGB24 | PixelFormat::L8),
            "desktop JPEG must be RGB8 or grayscale8, got {:?}", info.pixel_format);
    let pixels = header.width as usize * header.height as usize;
    let decoded = decoder.decode().context("JPEG decode")?;
    ensure!(decoded.len() == pixels * info.pixel_format.pixel_bytes(), "unexpected JPEG output size");
    let rgb = if info.pixel_format == PixelFormat::RGB24 {
        decoded
    } else {
        let mut rgb = Vec::with_capacity(pixels * 3);
        for value in decoded { rgb.extend_from_slice(&[value, value, value]); }
        rgb
    };
    Ok(DecodedFrame { sequence: header.sequence, generation, width: header.width, height: header.height,
                      rgb, received_at, decode_time: start.elapsed() })
}

/// Owns GL objects, but the enclosing Renderer deletes them before EGL teardown.
pub struct DesktopScreen {
    program: glow::Program,
    vao: glow::VertexArray,
    vertices: glow::Buffer,
    texture: glow::Texture,
    mvp: glow::UniformLocation,
    sampler: glow::UniformLocation,
    size: (u32, u32),
    latest_id: Option<(u64, u64)>,
    received_at: Option<Instant>,
}

impl DesktopScreen {
    pub fn new(gl: &glow::Context) -> Result<Self> {
        // SAFETY: The renderer's GLES3 context is current on this thread.
        unsafe {
            let program = gl.create_program().map_err(anyhow::Error::msg)?;
            for (kind, source) in [(glow::VERTEX_SHADER, SCREEN_VERTEX), (glow::FRAGMENT_SHADER, SCREEN_FRAGMENT)] {
                let shader = gl.create_shader(kind).map_err(anyhow::Error::msg)?;
                gl.shader_source(shader, source);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    let error = gl.get_shader_info_log(shader);
                    gl.delete_shader(shader);
                    gl.delete_program(program);
                    bail!("desktop shader compile: {error}");
                }
                gl.attach_shader(program, shader);
                gl.delete_shader(shader);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program) {
                let error = gl.get_program_info_log(program);
                gl.delete_program(program);
                bail!("desktop shader link: {error}");
            }
            let mvp = gl.get_uniform_location(program, "u_mvp").context("desktop u_mvp missing")?;
            let sampler = gl.get_uniform_location(program, "u_screen").context("desktop sampler missing")?;
            let vao = gl.create_vertex_array().map_err(anyhow::Error::msg)?;
            let vertices = gl.create_buffer().map_err(anyhow::Error::msg)?;
            let bytes: Vec<u8> = SCREEN_VERTICES.iter().flat_map(|value| value.to_ne_bytes()).collect();
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vertices));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &bytes, glow::STATIC_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 20, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, 20, 12);
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            let texture = gl.create_texture().map_err(anyhow::Error::msg)?;
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            gl.bind_texture(glow::TEXTURE_2D, None);
            let error = gl.get_error();
            ensure!(error == glow::NO_ERROR, "desktop GL initialization error 0x{error:x}");
            log("desktop_screen=ready geometry=quad_vbo");
            Ok(Self { program, vao, vertices, texture, mvp, sampler, size: (0, 0), latest_id: None, received_at: None })
        }
    }

    pub fn upload(&mut self, gl: &glow::Context, frame: &DecodedFrame) -> Result<()> {
        let identity = (frame.generation, frame.sequence);
        if self.latest_id == Some(identity) { return Ok(()); }
        ensure!(frame.rgb.len() == frame.width as usize * frame.height as usize * 3, "desktop RGB size mismatch");
        // SAFETY: Checked dimensions and RGB8 byte count match the upload, and
        // this texture belongs to the current renderer context.
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            if self.size != (frame.width, frame.height) {
                // sRGB desktop pixels are decoded to linear when sampled; the
                // existing sRGB eye target performs the matching output transfer.
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::SRGB8 as i32, frame.width as i32,
                    frame.height as i32, 0, glow::RGB, glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&frame.rgb)));
            } else {
                gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, frame.width as i32, frame.height as i32,
                    glow::RGB, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&frame.rgb)));
            }
            gl.bind_texture(glow::TEXTURE_2D, None);
            let error = gl.get_error();
            if error != glow::NO_ERROR {
                self.received_at = None;
                bail!("desktop upload GL error 0x{error:x}");
            }
        }
        self.size = (frame.width, frame.height);
        self.latest_id = Some(identity);
        self.received_at = Some(frame.received_at);
        if log_frame(frame.sequence) {
            log(&format!("desktop_uploaded seq={} size={}x{} receive_age_ms={} decode_ms={}", frame.sequence,
                frame.width, frame.height, frame.received_at.elapsed().as_millis(), frame.decode_time.as_millis()));
        }
        Ok(())
    }

    pub fn is_live(&self) -> bool {
        self.received_at.is_some_and(|received| received.elapsed() <= LIVE_FRAME_AGE)
    }

    pub fn size(&self) -> (u32, u32) { self.size }

    pub fn draw(&self, gl: &glow::Context, mvp: Mat4) {
        let matrix = mvp.to_cols_array();
        // SAFETY: The caller only draws a live, initialized screen on the
        // current context; all handles and uniforms were created by new().
        unsafe {
            gl.use_program(Some(self.program));
            gl.bind_vertex_array(Some(self.vao));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            gl.uniform_1_i32(Some(&self.sampler), 0);
            gl.uniform_matrix_4_f32_slice(Some(&self.mvp), false, &matrix);
            gl.draw_arrays(glow::TRIANGLES, 0, 6);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
    }

    pub fn destroy(&self, gl: &glow::Context) {
        // SAFETY: Called once, before the enclosing renderer releases EGL.
        unsafe {
            gl.delete_texture(self.texture);
            gl.delete_vertex_array(self.vao);
            gl.delete_buffer(self.vertices);
            gl.delete_program(self.program);
        }
    }
}

// JPEG row zero is the top row. UV zero therefore belongs to the quad's top.
const SCREEN_VERTICES: [f32; 30] = [
    -1.0, -1.0, 0.0, 0.0, 1.0,
     1.0, -1.0, 0.0, 1.0, 1.0,
     1.0,  1.0, 0.0, 1.0, 0.0,
    -1.0, -1.0, 0.0, 0.0, 1.0,
     1.0,  1.0, 0.0, 1.0, 0.0,
    -1.0,  1.0, 0.0, 0.0, 0.0,
];
const SCREEN_VERTEX: &str = r#"#version 300 es
precision highp float;
layout(location=0) in vec3 a_position;
layout(location=1) in vec2 a_uv;
uniform mat4 u_mvp;
out vec2 v_uv;
void main() { gl_Position=u_mvp*vec4(a_position,1.0); v_uv=a_uv; }
"#;
const SCREEN_FRAGMENT: &str = r#"#version 300 es
precision highp float;
uniform sampler2D u_screen;
in vec2 v_uv;
out vec4 out_color;
void main() { out_color=vec4(texture(u_screen,v_uv).rgb,1.0); }
"#;
