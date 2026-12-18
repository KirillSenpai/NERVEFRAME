# OpenStreamXR PCVR client adapter

Изолированная integration library, собственный workspace/lockfile. Root Cargo,
APK и рабочий desktop renderer этим crate не меняются. Код адаптера —
**MIT OR Apache-2.0**; ALVR и его dependencies сохраняют собственные лицензии.

ALVR `client_core/common/packets/session` закреплены на
[`a9f6542fa507a841f40ab4f3fcb531427cd02550`](https://github.com/alvr-org/ALVR/tree/a9f6542fa507a841f40ab4f3fcb531427cd02550).
Весь transitive graph не является MIT-only; до включения в APK нужны отдельные
notices/inventory, включая Git/workspace-inherited licenses и OpenVR header.
Обзор исходной поставки: [ALVR_BASELINE.md](../../docs/ALVR_BASELINE.md).

## Контракт

- `PcvrClient::new` требует внешний **неблокирующий** compressed sink. Внутри нет
  decoder, video queue, EGL/OpenXR context или app/server launcher. Payload
  заимствован только на время callback; false сообщает ALVR о saturation.
- Sink не должен блокировать, сохранять borrowed slice, выполнять I/O или
  вызывать adapter повторно. Пользовательский sink не должен захватывать strong
  reference на adapter/core. Сам adapter такого Arc cycle не создаёт.
- `request_resume/pause/shutdown` публикуют desired state и будят worker.
  Каждый pause также атомарно фиксирует обязательный disconnect: быстрый resume
  не отменяет его, а admission закрыт до завершения реального `core.pause()`.
  Это относится и к внутренним pause при неподдерживаемом stream, overflow или
  неверном timestamp. Shutdown терминален. Блокирующий `core.pause()` выполняется
  на worker. `poll_event` использует
  try-lock; consumer должен вычитывать события до None каждый frame. Event
  backlog ограничен 128; переполнение явно сообщает fault и
  приостанавливает stream, вместо молчаливого потери CSD/haptics.
- **Forwarding и report методы синхронны внутри ALVR.** Вызывать их из отдельного
  input/control producer. Это не обещание, что весь bridge безопасно выполнять
  в latency-critical XR render callback.
- `shutdown` и `Drop` **join worker**: выполнять после выхода из frame loop,
  до освобождения Android Activity/JNI context. Detach не используется, поскольку
  ALVR teardown обращается к JNI. Core startup сам запрашивает microphone/WifiLock.
- После `StreamingStarted` и `DecoderConfig` создать внешний decoder, затем
  вызвать `acknowledge_decoder_ready(stream)`. AV1 initialization в этом ALVR pin
  может быть пустым: это не desktop av1C/CSD21 контракт.
- `FrameStamp` сохраняет исходный `Duration` target timestamp и stream identity.
  Clock domain должен быть явно согласован с ALVR: caller использует проверенное
  OpenXR↔monotonic mapping (`XR_KHR_convert_timespec_time`), не произвольный cast
  raw XrTime или wall clock. Не преобразовывать frame stamp в PTS_us. ALVR decoder намеренно сохраняет
  наносекунды через MediaCodec; renderer обязан вернуть тот же stamp в reports.
  Reconnect и события обрабатываются с семантикой публичного ALVR API; callback
  не содержит независимого wire connection ID. Не считать generation полноценным
  сетевым fencing и не переиспользовать decoder после StreamingStopped.
- Tracking motion измеряется в `poll_time` одного XR clock domain и общего
  tracking space; ALVR сам предсказывает pose. Не передавать уже predicted pose
  как текущую sample. Eye views для `send_view_params` **head-local**; результат
  `compositor_views` — source poses в tracking space для данного decoded frame.
  Arrays исключают смешение нашей и ALVR версий glam; значения не нормализуются.
- Haptics сопоставляются только physical left/right device IDs. Unknown IDs не
  применяются; невалидные параметры дают fault. Жесты/face/body tracking не
  передаются. Touch primary/secondary — X/Y слева и A/B справа; Meta system button
  зарезервирован runtime и не экспортируется как обычная кнопка.

## Ограничения первого renderer

Capability advertisement выключает foveated encoding, HDR и 10-bit preference.
Фактически запрошенные foveation/HDR/upscaling/passthrough/post-processing,
forced software decode и известный 10-bit override отклоняются с событием и
pause request. Codec preference не выдаётся за negotiated codec: последний
приходит отдельным DecoderConfig. Color range/gamma и decoder options передаются
consumer, который обязан их реализовать. Протокол не сообщает отдельный
negotiated bit-depth: downstream decoder всё равно должен проверить output.

AHardwareBuffer lease/fence, stereo projection, orientation/crop/color fixtures
и все реальные on-device проверки остаются следующей работой. Этот crate сам по
себе не доказывает PCVR в нашем APK или performance superiority.

## Сборка и проверки

Нужен точный OpenVR submodule ALVR: `alvr_session/build.rs` читает его header даже
для Android. Direct core не требует upstream client_openxr/vendor loaders; наш
проверенный OpenXR loader может остаться owner-side. Default core feature выдаёт
link request `c++_shared`; это не доказывает наличие runtime dependency после
linker dead stripping. Проверить ELF NEEDED итоговой библиотеки/приложения и
упаковать exact NDK runtime с notices только если он действительно требуется.
Проверенный upstream core ELF в `artifacts/pcvr/alvr-client-core-build.json`
не содержит `libc++_shared.so` в NEEDED.
Не запускать upstream prepare-deps с глобальными installers ради этого adapter.

На Android `android-activity 0.6.1` уже инициализирует `ndk-context`; при прямом
Rust linking не выполнять повторную C-ABI инициализацию/освобождение context.
Manifest нужны ALVR network/WifiLock/microphone permissions. Внешняя C-ABI .so
имеет отдельный lifecycle и не является контрактом этого Rust adapter.

Pure `types.rs` тесты не создают ALVR context и проверяют geometry/time boundary.
`lifecycle.rs` проверяет observable disconnect/new stream generation при
coalesced pause/resume, terminal shutdown и pause во время блокирующего pause.
Их можно выполнить отдельно: `rustc --test src/types.rs` и
`rustc --test src/lifecycle.rs`; полноценный Android
build crate и on-device adapter integration выполняются отдельно. Tests не
подтверждают реальный транспорт/decoder/stereo/tracking в шлеме.
