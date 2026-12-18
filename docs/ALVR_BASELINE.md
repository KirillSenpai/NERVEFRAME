# ALVR: отдельный PCVR baseline и проверка компонентов

Проверено по публичным upstream sources 2026-11-06. Здесь сохранены план и фактический результат проверки неизменённых ALVR streamer и APK с Quest 3S и **The Lab**. Успех этого теста относится к ALVR upstream, а не доказывает наличие PCVR в OpenStreamXR.

## Фактический результат на Quest 3S — 2026-11-06

Закреплённые ниже APK и Windows portable ZIP ALVR **20.14.1** получены с проверенными хешами; отдельный GitHub APK установлен, portable streamer распакован. Пользователь вручную запускал ALVR, SteamVR и игру. Проверенный состав: **Quest 3S + SteamVR 2.18.4/build 25998080 + The Lab/build 7242747**. Пользователь подтвердил работу обоих физических контроллеров и действий: **«Да, в The Lab уже играю»**.

В baseline настроены **AV1, 2144×2240 на глаз, 72 Гц**. Это параметры конфигурации, а не измеренная частота показанных кадров. Первоначальное отсутствие контроллеров восстановилось; точная причина не изолирована. Предложенное отключение SteamVR Input 2.0 не подтверждено: в after-snapshot этот флаг и separate hand trackers остались включены. Не приписывать восстановление предложенному OFF-переключению; см. [ALVR-INPUT-001](ISSUES.md).

Звук, haptics, длительная стабильность и полная физическая задержка пока не приняты. Это успешный первый **upstream PCVR baseline**; в собственном APK **`org.openstreamxr.smoke` PCVR ещё не реализован**. Продолжение и ограничения фиксируются в [STATUS.md](../STATUS.md).

## Закреплённая версия

GitHub API `releases/latest` вернул stable **v20.14.1**, опубликованный `2025-07-14T18:23:54Z`. Tag указывает непосредственно на commit **`a9f6542fa507a841f40ab4f3fcb531427cd02550`**. Для первого baseline используем одинаковую версию streamer и клиента, без nightly и автоматического обновления. [Release](https://github.com/alvr-org/ALVR/releases/tag/v20.14.1), [commit](https://github.com/alvr-org/ALVR/commit/a9f6542fa507a841f40ab4f3fcb531427cd02550), [release API с asset digests](https://api.github.com/repos/alvr-org/ALVR/releases/tags/v20.14.1).

| Asset | Размер, байт | SHA-256 из GitHub asset digest |
| --- | ---: | --- |
| [alvr_client_android.apk](https://github.com/alvr-org/ALVR/releases/download/v20.14.1/alvr_client_android.apk) | 20936003 | `be68feeb02665e3d69f1cdbcabf38ea4d15c42868a7ec6b5e698dbefee4e4e36` |
| [alvr_streamer_windows.zip](https://github.com/alvr-org/ALVR/releases/download/v20.14.1/alvr_streamer_windows.zip) | 82981131 | `6fbb85432822e9e3162d29b2919cd843bd9805262aef0c4797ffec7c57654a83` |

Скачать в игнорируемый development cache, сверить размер и локальный SHA-256 до распаковки/установки. Полностью сохранить portable distribution, включая DLL и `licenses/`. Для воспроизводимости скачать конкретные URL выше; launcher с выбором «latest» не закрепляет этот baseline.

GitHub APK ожидается с package **`alvr.client.stable`**. Source manifest задаёт этот ID; упаковка GitHub сохраняет его, а Store flavor меняет на `alvr.client`. Перед установкой проверить **фактический** APK через Android SDK `aapt dump badging` или `apkanalyzer manifest application-id`, подпись и уже установленные пакеты. `org.openstreamxr.smoke` и пакет/подпись Virtual Desktop не заменяются. [Manifest](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/client_openxr/Cargo.toml#L26), [flavor packaging](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/xtask/src/packaging.rs#L95).

## Что именно лицензировано

Root MIT не является лицензией всех включённых исходников, DLL, шрифтов и SDK. Проверенные declarations и notices:

| Компонент в этом pin | Проверенный статус |
| --- | --- |
| `alvr_client_core` | MIT, наследуется от workspace; есть отдельный MIT LICENSE. [Cargo](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/client_core/Cargo.toml), [LICENSE](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/client_core/LICENSE). |
| `alvr_client_openxr` | Собственный код объявлен MIT через workspace. Cargo dependencies и включаемые Android OpenXR loaders требуют собственного inventory. [Cargo](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/client_openxr/Cargo.toml), [workspace](https://github.com/alvr-org/ALVR/blob/v20.14.1/Cargo.toml). |
| `alvr_server_core` | MIT declaration; авторы включают alvr-org и Valve. [Cargo](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_core/Cargo.toml). |
| `alvr_server_openvr` | Собственный код объявлен MIT; отдельно сохранён Valve notice. Это не заменяет notices вложенного C++/SDK кода. [Cargo](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_openvr/Cargo.toml), [LICENSE](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_openvr/LICENSE), [LICENSE-Valve](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_openvr/LICENSE-Valve). |
| Shared Rust: `common`, `packets`, `sockets`, `session` | MIT через workspace; `common` также имеет отдельный MIT LICENSE. Зависимости этих crates не становятся MIT автоматически. [common](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/common/Cargo.toml), [packets](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/packets/Cargo.toml), [sockets](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/sockets/Cargo.toml), [session](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/session/Cargo.toml). |
| OpenVR submodule | Valve BSD-3-Clause style source/binary notice; submodule commit `4c85abcb7f7f1f02adaf3812018c99fc593bc341`. [LICENSE at exact commit](https://github.com/ValveSoftware/openvr/blob/4c85abcb7f7f1f02adaf3812018c99fc593bc341/LICENSE). |
| NVIDIA wrapper и API header | `NvEncoder.h` содержит ссылку на NVIDIA SDK **EULA**; `nvEncodeAPI.h` отдельно имеет MIT permission notice, относящийся только к этому header. Нельзя считать wrapper MIT на основании лицензии API header. [NvEncoder.h](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_openvr/cpp/platform/win32/NvEncoder.h#L1), [nvEncodeAPI.h](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_openvr/cpp/alvr_server/nvEncodeAPI.h#L1). |
| Вложенные AMD AMF headers | Проверенный `Platform.h`: MIT и отдельный notice о правах на media standards. [Header](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_openvr/cpp/shared/amf/public/include/core/Platform.h#L1). |

**Официальный Windows streamer собран с `--gpl`.** Release workflow вызывает `cargo xtask package-streamer --gpl --ci`; dependency script скачивает BtbN `win64-gpl-shared` FFmpeg; build включает FFmpeg DLL. Это отдельный факт о сборке, а не изменение MIT declaration всех собственных ALVR crates. Не переносить наш текущий статус внешней LGPL FFmpeg сборки на upstream ALVR ZIP. [Release workflow](https://github.com/alvr-org/ALVR/blob/v20.14.1/.github/workflows/prepare-release.yml#L75), [dependency download](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/xtask/src/dependencies.rs#L56), [link/build flags](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_openvr/build.rs#L77).

Upstream packaging создаёт `licenses/ALVR.txt`, `Valve.txt`, при GPL-сборке пытается добавить `FFmpeg.txt`, а Cargo notices генерирует в `dependencies.html`. Source recipe использует изменяемый `latest`, одного commit ALVR недостаточно для восстановления всех скачанных бинарников; фактический asset проверен ниже. `about.toml` содержит allowlist нескольких лицензий, а не доказательство MIT-only состава. [Packaging](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/xtask/src/packaging.rs#L16), [Cargo allowlist](https://github.com/alvr-org/ALVR/blob/v20.14.1/about.toml).

Перед включением ALVR кода в продукт нужен отдельный inventory **выбранного target/features**: Cargo.lock, C++ files/headers, submodules, OpenXR loaders, shaders/assets, DLL и notices. Особое внимание — NVIDIA wrapper с EULA header и выбранная FFmpeg сборка. Этот обзор не является полным разрешением на перераспространение всего агрегата под MIT/Apache-2.0.

### Фактическое содержимое Windows ZIP

В скачанном asset с указанным SHA-256 проверены 21 ZIP entry и распакованные PE metadata. Root layout правильный: `ALVR Dashboard.exe`, `bin/`, `driver.vrdrivermanifest`, `licenses/`. Единственный EXE — **ALVR Dashboard.exe**; `ffmpeg.exe` в distribution отсутствует. Поэтому `ffmpeg -version/-buildconf/-L` выполнить над этой поставкой нельзя. Dashboard, SteamVR и DLL для этого аудита не запускались/не загружались: далее результаты статического чтения ресурсов PE и строк байтов DLL.

| Файл notice в asset | Байт | SHA-256 |
| --- | ---: | --- |
| `licenses/ALVR.txt` | 1093 | `126f3a3e99c05ba1f203d4c3e8d80ca87742659dfbf46be3e4ecb6b09819c01f` |
| `licenses/Valve.txt` | 1487 | `db64bcf32be090ca9d1ea7e3df5541a07f4cf5729206b44e57a1182f05554f3f` |
| `licenses/FFmpeg.txt` | 35147 | `8ceb4b9ee5adedde47b31e975c1d90c73ad27b6b165a1dcd80c7c545eb65b903` |
| `licenses/dependencies.html` | 615581 | `46baeaa4ab893bfbe544f042579805df022f2835d0a740748c7fcfc88d917f48` |

`FFmpeg.txt` действительно содержит GNU GPL Version 3. В `avutil-59.dll` найдена строка **`libavutil license: GPL version 3 or later`**. ProductVersion всех четырёх media DLL — **`n7.1.1-55-gca5c0a959d-20250714`**. Это другой FFmpeg, чем собственный внешний LGPL toolchain OpenStreamXR.

| Media DLL | Байт | FileVersion | SHA-256 |
| --- | ---: | --- | --- |
| `bin/win64/avcodec-61.dll` | 93420544 | 61.19.101 | `3aa76cbd9bd00dd1f3198cd3aceaa828ca5dabdb284f11ed48c9a40917595dec` |
| `bin/win64/avfilter-10.dll` | 29190144 | 10.4.100 | `ffc1e8d264bf1729115b7e4ae02ac3b77d40b23cdcdb403302eb4ee476b15528` |
| `bin/win64/avutil-59.dll` | 2836480 | 59.39.100 | `11290e337dcea000c6f06b647e93e2e1e9a372eea54482fb33968864fb064d0c` |
| `bin/win64/swscale-8.dll` | 700416 | 8.3.100 | `20986db81e7069628023b87044c60f119390103c63346706c46cfcd5bf7007b6` |

HTML notices реально содержат тексты Apache-2.0, BSD-2-Clause, BSD-3-Clause, BSL-1.0, CC0-1.0, ISC, MIT, MPL-2.0, OFL-1.1, Ubuntu Font Licence v1.0, Unicode v3 и zlib. Повторные headings — секции license text, а не достоверное число linked packages. Отдельный NVIDIA EULA файл среди четырёх `licenses/` entries отсутствует; repository header wrappers по-прежнему требует отдельной проверки перед переносом кода.

Полная embedded configuration string из `avutil-59.dll` (статическое извлечение, **не** результат запуска CLI):

```text
--prefix=/ffbuild/prefix --pkg-config-flags=--static --pkg-config=pkg-config --cross-prefix=x86_64-w64-mingw32- --arch=x86_64 --target-os=mingw32 --enable-gpl --enable-version3 --disable-debug --enable-shared --disable-static --disable-w32threads --enable-pthreads --enable-iconv --enable-zlib --enable-libfribidi --enable-gmp --enable-libxml2 --enable-lzma --enable-fontconfig --enable-libharfbuzz --enable-libfreetype --enable-libvorbis --enable-opencl --disable-libpulse --enable-libvmaf --disable-libxcb --disable-xlib --enable-amf --enable-libaom --enable-libaribb24 --enable-avisynth --enable-chromaprint --enable-libdav1d --enable-libdavs2 --enable-libdvdread --enable-libdvdnav --disable-libfdk-aac --enable-ffnvcodec --enable-cuda-llvm --enable-frei0r --enable-libgme --enable-libkvazaar --enable-libaribcaption --enable-libass --enable-libbluray --enable-libjxl --enable-libmp3lame --enable-libopus --enable-librist --enable-libssh --enable-libtheora --enable-libvpx --enable-libwebp --enable-libzmq --enable-lv2 --enable-libvpl --enable-openal --enable-libopencore-amrnb --enable-libopencore-amrwb --enable-libopenh264 --enable-libopenjpeg --enable-libopenmpt --enable-librav1e --enable-librubberband --enable-schannel --enable-sdl2 --enable-libsnappy --enable-libsoxr --enable-libsrt --enable-libsvtav1 --enable-libtwolame --enable-libuavs3d --disable-libdrm --enable-vaapi --enable-libvidstab --enable-vulkan --enable-libshaderc --enable-libplacebo --enable-libvvenc --enable-libx264 --enable-libx265 --enable-libxavs2 --enable-libxvid --enable-libzimg --enable-libzvbi --extra-cflags=-DLIBTWOLAME_STATIC --extra-cxxflags= --extra-libs=-lgomp --extra-ldflags=-pthread --extra-ldexeflags= --cc=x86_64-w64-mingw32-gcc --cxx=x86_64-w64-mingw32-g++ --ar=x86_64-w64-mingw32-gcc-ar --ranlib=x86_64-w64-mingw32-gcc-ranlib --nm=x86_64-w64-mingw32-gcc-nm --extra-version=20250714
```

Эта строка подтверждает GPL/version3/shared и codec-library flags фактической DLL. Она не устанавливает полную source provenance всех transitively included libraries и не заменяет отдельный distribution audit.

## Поддержка и граница desktop/PCVR

Upstream compatibility table перечисляет Windows 10/11 и Quest 1/2/3/**3S**/Pro. Windows NVENC encoder имеет явные ветки H.264, HEVC и AV1; Android decoder — MIME `video/avc`, `video/hevc`, `video/av01`. Это подтверждает реализацию путей; их качество и стабильность на нашем Quest 3S проверяет baseline. [Compatibility](https://github.com/alvr-org/ALVR/blob/v20.14.1/README.md#compatibility), [NVENC implementation](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_openvr/cpp/platform/win32/VideoEncoderNVENC.cpp#L149), [Android decoder](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/client_core/src/video_decoder/android.rs#L136).

PCVR путь: игра → SteamVR/OpenVR driver → eye textures/encoder → ALVR transport → Quest decoder/OpenXR presentation; tracking, buttons и haptics идут обратно. Windows direct-mode code обрабатывает отдельные eye textures и poses. Это другой источник кадров и контракт, чем наш DXGI desktop → AV1 → compositor quad. SteamVR desktop overlay не заменяет собственный desktop mode без SteamVR. Поддерживаем собственный desktop путь; ALVR оцениваем как базу PCVR. [Direct-mode source](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_openvr/cpp/platform/win32/OvrDirectModeComponent.cpp), [client API/events](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/client_core/src/lib.rs), [server API/events](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_core/src/lib.rs), [maintainer о desktop scope](https://github.com/alvr-org/ALVR/discussions/1084).

## Preflight и установка baseline

1. Дождаться установки The Lab. Сохранить текущие версии SteamVR, Windows GPU driver и Quest OS, выбранную сеть и частоту. The Lab официально требует SteamVR, поддерживает tracked controllers и standing/room-scale. [Valve game page](https://store.steampowered.com/app/450390/The_Lab/).
2. При закрытом SteamVR сохранить **байтовую копию** OpenVR path registry (`%LOCALAPPDATA%/openvr/openvrpaths.vrpath`) и фактического `steamvr.vrsettings`, список `external_drivers`, текущий OpenXR `ActiveRuntime` и ALVR-related firewall rules. Machine paths/backup хранить только в ignored local cache. Если ALVR APK уже установлен, записать package/version/signature и не обновлять/удалять его вслепую. Это наш preflight: автоматический backup этих данных upstream не подтверждён.
3. Проверить `vrpathreg.exe help`, затем его read-only `show`/`finddriver alvr_server` по синтаксису установленной версии. Valve рекомендует query перед регистрацией, чтобы избежать двойного драйвера. [Valve registration guidance](https://github.com/ValveSoftware/openvr/wiki/Local-Driver-Registration).
4. Распаковать проверенный ZIP в отдельную writable ASCII-папку cache. Driver root содержит `driver.vrdrivermanifest`; DLL расположена в `bin/win64/driver_alvr_server.dll`. Папка с манифестом регистрируется целиком; переносить DLL в каталог Virtual Desktop/SteamVR не нужно. [ALVR layout](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/filesystem/src/lib.rs#L217), [manifest](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/xtask/resources/driver.vrdrivermanifest).
5. Установить только проверенный GitHub ALVR APK с отдельным ID. Он может быть установлен рядом с OpenStreamXR и Virtual Desktop. Перед игровым тестом открыть ALVR в Quest; другие приложения остаются установленными. Не менять/патчить reference binaries.
6. Запустить `ALVR Dashboard.exe`, следовать setup wizard. Добавление upstream firewall rules — отдельное системное изменение с UAC; разрешать только требуемый доступ, не выключать firewall/защиту. Upstream правило называется `SteamVR ALVR vrserver` и привязано к SteamVR `vrserver.exe`. Микрофон и установка Virtual Audio Cable для первого теста не нужны. [Firewall source](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_io/src/firewall.rs).
7. Использовать обычное **Wi-Fi streaming**, оставить Quest на заряднике. Не включать ALVR wired mode для этого baseline: launcher в wired mode может завершить системный ADB server, в том числе запущенный другим инструментом. [Launch source](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/dashboard/src/steamvr_launcher/mod.rs#L107).
8. Запустить SteamVR через Dashboard, открыть ALVR в Quest, нажать `Trust` только у своего headset. Начать с AV1; HEVC — отдельный контрольный прогон при тех же параметрах. Зафиксировать codec, bitrate, encoded/per-eye/render resolution, SteamVR scale и refresh rate. Для первого соединения снизить разрешение/bitrate при необходимости, а улучшения сравнивать в одинаковых условиях. Upstream рекомендует Ethernet к ПК и качественный 5 GHz Wi-Fi. [Installation](https://github.com/alvr-org/ALVR/blob/v20.14.1/wiki/Installation-guide.md), [recommendations](https://github.com/alvr-org/ALVR/blob/v20.14.1/wiki/Information-and-Recommendations.md).

В **v20.14.1 source** запуск снимает registration других путей, содержащих `alvr`, и регистрирует текущий root. Non-ALVR entries сохраняются: функция меняет набор `external_drivers` с сохранением остальных JSON fields. Старое описание wiki об отключении всех сторонних драйверов не считать точным описанием этой версии. Отдельного sandbox для SteamVR registration нет — требуется preflight/rollback. [Launcher](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/dashboard/src/steamvr_launcher/mod.rs#L122), [registry mutation](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_io/src/openvr_drivers.rs#L19).

Для выбранного The Lab используем SteamVR path. **Не переключать системный OpenXR ActiveRuntime с VirtualDesktopXR только ради этого теста:** ALVR streamer здесь устанавливает OpenVR driver, а не свой Windows OpenXR runtime. Это решение для данного baseline; выбор runtime для будущих OpenXR-игр проверяется отдельно.

## Что измерить в The Lab

- Сначала SteamVR lobby: stereo, масштаб/высота, head pose, обе руки, кнопки/стики, trigger/grip и haptics.
- Затем 10–15 минут The Lab: минимум одна сцена с движением/вводом, например Longbow или Slingshot; отметить поведение кнопок и vibration, качество движущихся деталей, стабильность и reconnect/lifecycle.
- Сохранить ALVR session/log/statistics и SteamVR frame timing: game CPU/GPU frame time, encoded/sent/decoded/rendered rates, drops, network loss/jitter и resolution/codec. Не называть dashboard total latency измеренной motion-to-photon задержкой. Общий FPS не заменяет отдельные счётчики этапов.
- Повторить короткий одинаковый сценарий AV1/HEVC. Успех записать как **upstream ALVR v20.14.1 + The Lab**, ограничения и непроверенные пункты — явно. Для превосходства над другим продуктом нужны сопоставимые измерения, одного успешного запуска недостаточно.

## Откат

1. Выйти из игры, корректно остановить SteamVR и ALVR; не править path registry при работающем `vrserver`.
2. Удалить registration **только ALVR portable root** через Dashboard `Installation → Registered drivers → Remove` либо установленный Valve `vrpathreg removedriver <ALVR root>` после проверки `help`. Не выбирать Virtual Desktop entry. [Dashboard removal](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/dashboard/src/dashboard/components/installation.rs#L67), [Valve guidance](https://github.com/ValveSoftware/openvr/wiki/Local-Driver-Registration).
3. Проверить path registry против preflight: исходные non-ALVR drivers и runtime должны сохраниться. Полный backup восстанавливать только при закрытых процессах и после проверки, что не затрёт другие намеренные изменения с момента snapshot; обычно достаточно снять ALVR registration.
4. Если правила firewall добавлялись именно этим тестом, убрать только эти правила через ALVR `Remove firewall rules`; сохранить прежние одноимённые правила согласно preflight. Не удалять существовавшие правила/аудиодрайверы.
5. При необходимости удалить **только новый ALVR test APK** с подтверждённым package ID. OpenStreamXR, Virtual Desktop и их данные не затрагивать. Проверить возврат обычного сценария Virtual Desktop/SteamVR и исходный ActiveRuntime.

## Минимальная интеграция после baseline

1. Сохранить воспроизводимый upstream результат и полный asset/notice inventory.
2. Собрать **неизменённый** source pin с lockfile и закреплёнными SDK/submodules; отдельно выбрать features. Сопоставить с binary baseline. Проверить лицензии всех реально включённых частей до распространения fork.
3. Использовать `alvr_client_core`/`alvr_server_core` как кандидаты на границу интеграции: они имеют library/C API и события tracking/input/haptics/video, но требуют ALVR session/transport/decoder contracts. Это не drop-in декодер для нашего протокола. Сначала минимальный adapter с тем же upstream peer, затем parity tests. [Client library declaration](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/client_core/Cargo.toml#L8), [server library build](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/xtask/src/build.rs#L27).
4. Интегрировать PCVR под собственной идентичностью и сохранить независимый desktop mode. Не объявлять поддержку PCVR нашего APK, пока игра не проходит через наш установленный package с проверенными stereo/tracking/controllers/audio/lifecycle и измерениями.
