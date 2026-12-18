# NERVEFRAME project guidance

## Objective

Build a free, open-source Windows-to-Quest application covering both a VR desktop and PCVR streaming. Virtual Desktop is the minimum product benchmark: aim to match its core functionality and quality and measurably outperform it, especially in latency, visual fidelity and sustained smoothness. Mere resemblance, basic functionality or feature parity alone does not fulfill the user's objective. The primary test headset is Meta Quest 3S. Rust is the preferred language for the core. Evaluate ALVR as the PCVR base; make architecture decisions using measurements and verified dependency licenses.

## Persistent product priority — user instruction, 2026-11-06

- Target the best practical result on the supported hardware: minimize end-to-end and motion-to-photon latency while maximizing image quality, readability, responsiveness and stable frame delivery.
- Treat Virtual Desktop as a measured reference to equal or exceed, not a ceiling. Demonstrable superiority is an explicit project priority.
- Use docs/VIRTUAL_DESKTOP_PARITY.md as the cross-product backlog, including game discovery, launch from the headset, SteamVR, Rift/OpenXR compatibility, desktop/AR, media, networking and diagnostics. First accept parity for the Windows-to-Quest scope, then substantiate improvements against the reference. Update the matching acceptance gate after each implemented step.
- A working prototype is only an intermediate validation step. Never redefine success around limitations of the current implementation or call an inferior prototype the completed product.
- Choose capture, transport, codecs and rendering for the target result. AV1 and HEVC are first-class candidates; H.264 may remain a compatibility/diagnostic path. Select defaults through actual hardware capability and comparative measurements, rather than implementation convenience or codec novelty alone.
- Compare matching hardware, network, scene, resolution, refresh rate and image-quality targets. Do not obtain an apparent latency/FPS win by silently lowering quality, dropping required functionality or changing the measurement definition.
- Preserve the clean-room and open-source requirements while pursuing performance. Record measured improvements, regressions and unknowns separately; do not claim superiority before evidence supports it.
- Use docs/PRODUCT_TARGET.md as the product acceptance reference in planning, implementation, review and testing. New agents and future chats must retain this priority.
- Persistent UI direction, explicitly reaffirmed 2026-11-09: the interface is inspired by Sword Art Online / NerveGear. Use this direction for the Quest connection screen, workspace, games menu, keyboard, HUD, and Windows host controls. The user chose NERVEFRAME as the full visible product name on 2026-11-10. Use NERVEFRAME Desktop, NERVEFRAME PCVR and NERVEFRAME Host. OpenStreamXR is the previous name and remains in technical IDs for compatible updates. Use our own assets and identity. Follow docs/UI_DIRECTION.md and validate headset readability and frame pacing.
- Product boundary reaffirmed 2026-11-09: the user installs NERVEFRAME Host on Windows and opens NERVEFRAME on Quest for desktop, AR and PCVR. The official ALVR Dashboard/Streamer is a development peer and benchmark only. Ship PCVR through our own setup, pairing, launcher and diagnostics. Pinned ALVR source components may be bundled with verified licenses and notices when they meet the performance and stability targets. Accept the standalone flow with the official ALVR apps absent and SteamVR present for SteamVR games.
- Mandatory scope reaffirmed by the user: PCVR games and full Windows desktop operation in VR and AR. Include pointing, clicking, scrolling, dragging Windows windows and keyboard input, plus six-degree screen placement, rotation, scale/distance, world-locked placement and head follow. Use docs/DESKTOP_PARITY.md for desktop details and docs/FUNCTIONAL_ACCEPTANCE.md for headset test gates. Implement observed behaviors with our own code and measure improvements on matching hardware, network and scenes.

## Current implementation

The desktop preview grew from the initial Rust/OpenXR/GLES smoke application into package `org.openstreamxr.desktop`. Desktop 0.3.1 validated native 3440×1440 AV1 over DXGI/NVENC, hardware MediaCodec/SurfaceTexture and a full-resolution OpenXR quad layer on Quest 3S. The user approved the image, tracking, zoom, lifecycle and automatic host-restart recovery. DXGI removed the reported physical cursor flicker. Short decoder and texture-latch counts are pipeline telemetry. Desktop transport still uses loopback TCP through ADB, and desktop audio, direct LAN setup and comparative performance remain open. See STATUS.md and docs/SURFACE_LATCH_FOLLOWUP.md for evidence.

A separate unchanged ALVR 20.14.1 baseline has launched The Lab through SteamVR 2.18.4 on the Quest 3S; the user confirmed interactive gameplay with both controllers. This is not PCVR implemented in our APK. An initial missing-controller issue recovered during troubleshooting, but the proposed Input 2.0 OFF setting was not observed in the actual working configuration (it remained true); do not record that hypothesis as a proven fix. Preserve STATUS.md and docs/ISSUES.md distinctions when proceeding to integration.

An isolated `crates/pcvr-client` library wraps pinned ALVR core APIs. Source-built upstream Android core and Windows non-GPL driver passed static checks. The separately installed ALVR build remains a comparison baseline. Our loopback-management driver has also passed the runtime test below. See docs/PCVR_INTEGRATION.md for source builds and docs/PCVR_LICENSE_COLLECTION.md for open notice items.

The previews have separate packages. Desktop 0.4 added screen grab, rotation, distance/scale, head follow and opt-in controller mouse input. Quest 3S tests confirmed cursor/drag, right click, scrolling, safe release on Meta menu return and placement controls. PCVR 0.1.4 uses the ALVR-based Android client with hardware decoding, stereo composition and Touch input. SteamVR Home stereo and both Touch were confirmed in 0.1.3. The user confirmed repeated teleports after the vibration fix in 0.1.4. See docs/FUNCTIONAL_ACCEPTANCE.md and STATUS.md for exact outcomes.

Desktop Preview 0.5 adds room passthrough on left Y and an EN/RU keyboard on right A. The user confirmed room plus desktop, both layouts typing to Windows and the follow-up AR/VR switch check on Quest 3S. Keep full-resolution desktop video and live input in both surroundings.

On 2026-11-10, the user manually activated our staged ALVR-based Windows driver with HTTP management bound to 127.0.0.1, launched SteamVR through our library, configured AV1/72 Hz and trusted the discovered Quest through our local scripts. SteamVR loaded our DLL with the official Dashboard closed. The user confirmed SteamVR Home and The Lab on PCVR Preview 0.1.4, including teleportation, audio and Touch haptics. Preserve the distinction between this local success and clean-install acceptance with official ALVR absent. See STATUS.md and docs/PCVR_INTEGRATION.md for test evidence and reversible registration.

NERVEFRAME 0.6.0 combines Desktop, AR and PCVR under one Android activity and package `org.openstreamxr.desktop`. Desktop opens first. The Games panel either queues The Lab and switches automatically or enters an already running SteamVR session. Hold both Touch thumbstick clicks for 1.25 seconds to return. Modes release their OpenXR sessions and streaming resources in sequence. The unified app has its own PCVR client identity and needs first-time driver trust. Build it with `Build-Android.ps1 -Offline -LocalTest` and track Quest 3S results separately from the legacy APKs in STATUS.md.

NERVEFRAME 0.6.1 stores the single-screen workspace and AR choice privately on Quest. A local Meta anchor supplies a room-relative pose across XR sessions when it can be located. Fall back to saved view-relative placement with a bounded wait, and restore the actual head offset for HeadFollow. Keep workspace writes off the frame thread and store coordinates only on the device. Device evidence for physical placement and fallback belongs in STATUS.md and the D09 acceptance gate.

NERVEFRAME 0.6.2 adds local PCVR passthrough with a configurable chroma key. Hold left X+Y for 750 ms in integrated PCVR to toggle it. The headset composites room and a premultiplied-alpha stereo projection, using the existing video stream. Since 0.6.4 the default key is pure blue RGB 0,0,255; an explicit existing JSON key overrides the default and is not migrated automatically. The key must match the game's camera background. Launch the OpenVR test scene manually once SteamVR and the headset are ready. Follow docs/PCVR_INTEGRATION.md and docs/HAND_INPUT.md for the manual test, and keep device acceptance distinct from build and installation.

On 2026-11-24 the user requested hand tracking as an alternative to Touch in Desktop and PCVR. In 0.6.4, shared optional XR_EXT_hand_tracking and XR_FB_hand_tracking_aim input feeds Desktop pointing/pinch/grab and PCVR's 26 STAGE-space joints, pinch-as-trigger and curl-as-grip. Touch has priority independently per hand. Source/focus loss releases input; acquisition requires opening the hand. PCVR local commands require a deliberate left-only 300 ms prefix before adding the right hand; after capture, game buttons are neutral until both hands open. The first 300 ms are still ordinary game input. Desktop captures its local prefix immediately, with no 300 ms delay. Read docs/HAND_INPUT.md. Test desktop actions, PCVR skeleton/fingers, game actions and Touch switching separately; visible game hands and correct game ray direction depend on bindings and are not established by skeleton transmission.

The final 0.6.4 ARM64 build, APK signature and 16 KB alignment passed, and the APK was installed on Quest 3S (artifacts/test-results/20261124T072733913Z/report.json). During manual startup the observation report artifacts/test-results/20261124T072831317Z/report.json recorded FOCUSED with unique_stereo increasing from 1106 to 1801. HAND_TRACKING permission was granted, and native EXT+FB aim trackers were created in Desktop and PCVR. Tests passed: 4 shared hand tests (count once), 4 Desktop gesture tests, 8 PCVR input tests and 13 isolated driver-setting tests. The user prepared a pure-blue background in the OpenVR test scene and manually saved ConfigureHands -HandSkeletonMode Controller; the loaded driver now confirms separate trackers false and Linear true, preserving 80 Mbps. Do not repeat or automate those application actions. Consult STATUS.md and VERSIONS.md for evidence. On Quest 3S in 0.6.4 the user confirmed the room and objects in the OpenVR test scene in both eyes after X+Y, both hands and fingers moving after switching from Touch, and right-pinch button selection. Touch-to-hands switching and returning from the Meta system menu preserved passthrough, fingers and selection without stuck presses. These specific OpenVR scenarios are accepted. Desktop hands, fist/grab game actions, local hand commands, recentering with passthrough, edge quality, sustained performance and reference comparisons remain untested.

NERVEFRAME Desktop 0.5.2 and PCVR 0.1.6 passed a cold game-launch test on Quest 3S. An explicit game selection from Desktop opens SteamVR and queues The Lab. The user manually opens PCVR; the first fresh FOCUSED stereo frame triggers the game once through the authenticated ADB loopback service. The user confirmed The Lab appeared without relaunching it from Windows. See STATUS.md for evidence and docs/ISSUES.md for the separate open first-recenter blue-screen/audio routing bug.

The receiver-based Windows Host starts Desktop NVENC only after video authentication and stops it on receiver disconnect. A manual Desktop stop freed one NVENC session during PCVR, but visual artifacts still occurred. PCVR 0.1.7 recorded a decoder stall with a full input path. In 0.1.8 keep each decoder image timestamp unique and preserve the original ALVR pose stamp separately. Retire skipped mappings at the output watermark and allow one automatic stall reconnect per XR session. STAGE recentering keeps the stream and rebases a valid cached stereo pair. Use VERSIONS.md and STATUS.md for actual deployment and Quest acceptance, and keep intermittent microglitches separate from the decoder stall and recentering issues.

## Working conventions

- Use this repository as the canonical source, not the original generated chat export folder.
- Explain progress and results in Russian. Code identifiers may use English.
- During interactive PCVR/headset tests, the user launches applications, clicks controls and changes test settings manually. Give concise instructions; do not use Computer Use or automate those interactions unless the user explicitly requests it again. Read-only log/configuration diagnostics remain separate from application control.
- Preserve the user's changes and existing repository history.
- Do not replace the installed Virtual Desktop application or use its package ID/signature.
- Keep machine paths, caches, development signing keys, and device addresses in ignored local configuration. `.local/toolchain.json` supplies `workRoot`, toolchain and ADB paths.
- Keep Cargo.lock and third-party notices. The smoke application code is MIT OR Apache-2.0.
- Follow docs/CLEAN_ROOM.md. Implementation agents use public APIs, licensed open-source code and sanitized behavioral specifications. Keep raw original-derived research outside this repository and out of implementation-agent context. Do not treat a clean-room workflow as a guarantee against legal claims.

## Build and test

PowerShell 7 from the repository root:

```powershell
./scripts/Build-Android.ps1 -Offline -LocalTest
./scripts/Test-Quest.ps1 -Install
./scripts/Build-QuestPcvr.ps1 -Offline -LocalTest
./scripts/Enable-QuestWifi.ps1
./scripts/Build-Host.ps1
./scripts/Start-DesktopSession.ps1
./scripts/Inspect-DesktopSession.ps1
./scripts/Stop-DesktopSession.ps1
```

The first wireless ADB enablement needs authorized USB. Once connected, the headset can remain on its wall charger. Do not reset device settings or disable the guardian for routine tests.

For native changes, verify an actual ARM64 Android build, APK signature/alignment, device startup, OpenXR FOCUSED state and rendered frames. Have the user verify stereo image, head/controller tracking and input when behavior changes. Record untested items explicitly. A simulator or a successful build does not establish headset compatibility or performance superiority.

The first on-device run exposed an Adreno GLSL compiler rejection of nested constant arrays indexed by gl_VertexID. The fixed renderer uses a real interleaved VBO. Keep the proven VBO path unless a measured need justifies changing it.

## Persistent context

STATUS.md and artifacts/test-results preserve the first successful Quest 3S test. The development machine has Windows 11, an RTX 4060 and Ryzen 5 5600.

For autonomous sessions read docs/AUTONOMY.md and WORKLOG.md after HANDOFF.md and VERSIONS.md. Only one coordinator writes in a given checkout. Use verified local backups before editing and after each checkpoint. Keep changes local unless the owner explicitly requests publication for that work. Preserve private test details outside version control.

The 0.7.x Desktop client also supports direct LAN pairing. Use docs/LAN.md for current instructions. Earlier ADB-only and separate-package notes below or above describe historical previews. Read the newest acceptance entries before planning device tests.

Start any handoff with HANDOFF.md and VERSIONS.md. Update the version ledger and STATUS.md after new builds or acceptance runs. The first public GitHub milestone is 0.1 Alpha. The user decides when the verified behavior is sufficient and explicitly authorizes publication. Local preview version numbers are independent of the public milestone.
