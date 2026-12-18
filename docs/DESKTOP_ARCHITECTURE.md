# Desktop streaming architecture

## Hardware-video path, stage 0.3

Windows primary monitor → FFmpeg DXGI/DDAGrab D3D11 frames → NVENC AV1/HEVC/H.264 → bounded Rust bitstream demux → authenticated video protocol v2 → loopback TCP/ADB reverse → Quest hardware MediaCodec → SurfaceTexture/external OES texture → OpenXR.

The host keeps video, input and game listeners open for the session. An authenticated video receiver starts a fresh FFmpeg encoder and ring. A receiver disconnect releases the encoder and closes its pipe readers, so PCVR can use the hardware without background desktop capture. A returning desktop receiver gets fresh codec configuration and an independent first frame. Watch `video_encoder=started` and `video_encoder=stopped` in the Windows host log.

AV1 is the default profile: native monitor resolution, 60 FPS target, 40 Mbit/s, 8-bit. HEVC is selectable, H.264 remains diagnostic. A missing hardware encoder/decoder is reported rather than silently selecting a software path. The externally supplied FFmpeg process, provenance and licenses are documented in [MEDIA_TOOLCHAIN.md](MEDIA_TOOLCHAIN.md). Native 10-bit conversion has not passed validation and is not claimed.

The encoded ring holds eight access units. Predictive frames retain ordering; on a ring gap the sender waits for an independent frame and sends codec configuration plus a discontinuity marker before it. Video packets have bounded payloads and dimensions; the Android worker keeps one bounded compressed packet under assembly and drains hardware outputs while waiting for input. Outdated decoded outputs may be discarded, but compressed predictive frames cannot be arbitrarily dropped.

The render thread owns EGL and SurfaceTexture; the background worker owns MediaCodec. Decoded pixels never pass through Rust CPU memory. Version 0.3.1 copies each newly latched OES frame into a source-resolution XR swapchain and submits a core compositor quad. This avoids intermediate video rasterization into the smaller per-eye projection footprint. Right-stick Y changes distance from 1 to 4 m; click resets 2 m. The transparent foreground projection retains the proven cube/controller VBO; its controller markers overlay the desktop without shared inter-layer depth. If quad creation/copy fails, projection video remains the fallback. The user approved the image, controls and lifecycle on the actual headset. Device display pixels and angular size still bound readability.

The stream PTS is relative codec time, not a synchronized Windows-to-headset clock. Decoder-output rates, SurfaceTexture-latch rates and XR-render rates measure different stages. None is end-to-end latency, motion-to-photon latency or proof of a frame reaching the display. The development ADB transport is still not the final standalone pairing/network architecture.

## Historical JPEG preview v0.2

The purpose of this stage is an actual Windows desktop inside the existing native Quest application, with a measurable and replaceable pipeline.

This is a historical description of the v0.2 prototype. The permanent product target is [at least reference-level quality and functionality, with measured improvements over Virtual Desktop](PRODUCT_TARGET.md). Prototype convenience does not set the final architecture or acceptance bar.

## Current path

Windows primary monitor → GDI capture/scale → CPU JPEG encoder → authenticated bounded frame protocol → loopback TCP listener → ADB reverse through the existing Wi-Fi connection → background JPEG decode on Quest → latest-frame slot → GLES texture → world-space OpenXR screen.

The host and receiver each retain the latest frame, without an unbounded application queue. Rendering and head/controller tracking run independently of network reads and JPEG decoding. Network loss causes a stale-screen timeout and the diagnostic cube fallback; the receiver retries automatically.

Session credentials are generated locally and placed in the app's private files through its debug identity. The host binds loopback. This development transport is not the final standalone pairing or encrypted LAN protocol.

## Verified settings and limits

The first live test used maximum 1280×720, source aspect ratio preserved, JPEG quality 80 and a configured 15-frame/s cap. The current ultrawide primary monitor produced 1280×536 frames. Host capture and encode took approximately 49–57 ms in sampled logs; this is a stage timing, not end-to-end or motion-to-photon latency.

The user confirmed that the desktop is visible and updates, with no freezes. They reported poor/shimmering image quality and low FPS. This is a successful connectivity/rendering milestone and an unsuccessful product-quality result. Treat image quality and motion smoothness as open work.

The protocol enforces a maximum 2560×1440 image and an 8 MiB compressed payload. JPEG metadata must independently match the wire header before decoded-pixel allocation. These are prototype resource bounds, not final product specifications.

## Next implementation decision

Replace CPU GDI/JPEG transport with a GPU-oriented capture and hardware video path. Evaluate Desktop Duplication/Windows Graphics Capture, NVENC or a suitable Windows hardware encoder, and Android MediaCodec with GPU surface interop. Compare this with adopting tested, suitably licensed ALVR components before choosing an implementation.

Define resolution, codec, frame pacing, bitrate and latency targets using the clean-room feature matrix and real Quest 3S tests. Quality presets must account for text readability and the actual source monitor aspect ratio. Audio, pointer/keyboard control, independent pairing and PCVR gameplay remain separate stages.
