# PCVR integration: границы и проверка сборки

Дата: 2026-11-06. Исходная проверка — The Lab на неизменённом ALVR 20.14.1 и Quest 3S. Пользователь подтвердил управление обоими контроллерами, затем дал общий положительный ответ на проверку звука, вибрации, прицеливания и рывков. Точная сцена и длительность этой ручной проверки не зафиксированы; это не длительный термотест.

## OpenVR и игровой passthrough

### Выбор рендера и битрейта

Окно Windows `./scripts/Open-PcvrSettings.ps1` запускается в PowerShell 7 с `-STA`. Оно читает зарегистрированный staging из локальной конфигурации и показывает сохранённые настройки драйвера. Изменение выбора применяется отдельной кнопкой.

| Профиль | Ширина рендера и потока на глаз | Назначение |
|---|---|---|
| Высокая детализация | 2688 px | Больше деталей с повышенной нагрузкой |
| Баланс | 2144 px | Проверенное исходное разрешение текущего PCVR |
| Сложные сцены | 1792 px | Меньше нагрузка и детализация |

Высота вычисляется по пропорциям гарнитуры. Профиль действует на весь драйвер. После смены разрешения пользователь перезапускает игру и SteamVR вручную. Битрейт задаётся независимо в пределах 10–200 Мбит/с и применяется в активном потоке. Для командного интерфейса используйте `Manage-PcvrClients.ps1 -Action ConfigureQuality -StagePath <stage> -RenderPreset Balanced` либо `-BitrateMbps 80`. Без явно переданного параметра соответствующая настройка сохраняется.

В контрольной сцене OpenVR проверьте разрешение на глаз по журналу рендера. DLSS может уменьшить исходный кадр до его передачи в SteamVR. Полноразмерный видеопоток и высокий битрейт не восстанавливают информацию, потерянную при таком рендере. В прогоне 24 ноября зафиксировано уменьшение базы с 2144×2240 до 635×663 на глаз, включая UI. Подробности и результат перезапуска в [ISSUES.md](ISSUES.md#pcvr-quality-001--блоки-сжатия-и-ступенчатые-контуры-в-openvr).

### Проверка комнаты в игре

В NERVEFRAME 0.6.2 добавлен локальный игровой passthrough по `XR_FB_passthrough`. Удержание X+Y на левом Touch 750 мс переключает комнату и удаление выбранного цвета в стереопотоке. В начале PCVR этот режим выключен. В Meta menu слой приостанавливается и возвращается с фокусом. Жест выхода в Desktop остаётся удержанием обоих стиков 1,25 с.

Для первого прогона контрольной сцены OpenVR используйте действующую регистрацию нашего драйвера. На ПК вручную откройте SteamVR. В NERVEFRAME нажмите левый стик как кнопку и выберите **Войти в PCVR**. Эта кнопка доступна при отсутствии Desktop Host. Дождитесь игрового стереопотока, затем запустите сцену в режиме OpenVR через штатное меню или средство запуска игры.

Для смешивания с комнатой задайте в сцене однотонный фон камеры, совпадающий с ключом NERVEFRAME. С версии 0.6.4 по умолчанию выбран чистый синий RGB 0, 0, 255. В 0.6.2–0.6.3 это был RGB 0, 71, 187. Явный приватный профиль имеет приоритет. Если видны небо, стены или другие декорации, скройте их в тестовой копии сцены, оставив нужные объекты. Однотонный фон должен быть видим за ними в обоих глазах.

Параметры NERVEFRAME читаются при входе в PCVR из приватного `files/pcvr-passthrough.json`. Отсутствующий файл использует следующие значения.

```json
{"version":1,"keyRgb":[0,0,255],"threshold":0.08,"softness":0.03}
```

Порог измеряет расстояние между цветами RGB, делённое на √3, после компенсации диапазона декодера. Цветовой переход формирует alpha в существующем шейдере, затем исходный цвет корректируется и записывается с premultiplied alpha. При активном слое комнаты проекция использует `BLEND_TEXTURE_SOURCE_ALPHA`. Параметры сопоставления не эквивалентны одноимённым ползункам других приложений. [OpenXR alpha blending](https://registry.khronos.org/OpenXR/specs/1.1/man/html/XrCompositionLayerFlagBits.html)

Проверить оба глаза, Touch, звук, вырезание фона без удаления объектов другого цвета, повторное включение и выключение X+Y, возврат из меню Meta и рецентрирование. До ручного подтверждения эти сценарии остаются открытыми в [функциональной приёмке](FUNCTIONAL_ACCEPTANCE.md). Удаление однотонного цвета может затронуть предметы того же цвета и дать кайму на тонких границах. Сегментация сцены и точная настройка краёв требуют отдельных проверок.

## Выбранная граница

Использовать прямой Rust API `alvr_client_core` закреплённого commit `a9f6542fa507a841f40ab4f3fcb531427cd02550`. Core предоставляет сеть, ALVR protocol, audio, события и статистику. OpenXR session и EGL остаются у нашего приложения; рабочий desktop quad сохраняется независимым режимом.

Адаптер в `crates/pcvr-client` используется нашим Quest-приложением `org.openstreamxr.pcvr`. На 0.1.4 пользователь сыграл в The Lab и подтвердил восстановление после исправления сбоя телепорта. Для этого теста сервер и драйвер на Windows предоставляет отдельно запущенный ALVR 20.14.1. Режим рабочего стола и AR использует наш Windows host и собственный видеотракт. [Результаты на Quest](../STATUS.md).

## Целевой комплект OpenStreamXR

Пользователь устанавливает **OpenStreamXR Host** на Windows и открывает **OpenStreamXR** на Quest. Наш интерфейс управляет сопряжением, рабочим столом, AR, запуском игр, переключением режимов и диагностикой. PCVR может использовать закреплённый код ALVR как внутренний компонент при проверенных лицензиях, стабильности и задержке. Для игр SteamVR остаётся их runtime.

На ПК предстоит собрать интегрированный игровой сервер и OpenVR-драйвер, провести подключение через собственный интерфейс и связать жизненный цикл со SteamVR. Приёмка — чистая установка нашего комплекта, открытие SteamVR Home и The Lab, ввод обоих Touch, выход и повторное подключение. Официальные ALVR Dashboard, Streamer и Quest-клиент в этом сценарии отсутствуют. Официальная сборка остаётся отдельным ориентиром для сравнительных тестов.

## Контракты адаптера

- Capabilities берутся из реального runtime/device probe. Неподдерживаемые пока foveation/HDR/10-bit режимы не следует объявлять поддерживаемыми. Скрытая подмена профиля недопустима; ограничения первого прототипа должны быть видны в отчёте теста.
- Передавать локальные eye poses/FOV, head/Touch motion, interaction profile, кнопки. Разные версии `glam` преобразовывать через явные массивы, не через layout casts.
- Сохранять ALVR target timestamps как точный `Duration`; это не относительные desktop `pts_us`. Передавать decoded/compositor/submit отчёты по тому же timestamp и использовать связанные с ним poses/FOV.
- Блокирующий lifecycle core выполнять вне XR frame loop. Прямые методы отправки input тоже могут брать network locks; им нужен отдельный input/control producer, а не обещание полностью неблокирующего I/O на render thread.
- При прямом Rust dependency не инициализировать и не освобождать повторно `ndk-context`, которым владеет `android-activity`.

## Почему видеотракт требует отдельного адаптера

В ALVR 20.14.1 AV1 DecoderConfig пустой; кадры поступают как raw OBUs. Наш desktop path получает полный `av1C` и не является готовым декодером ALVR protocol. Upstream также намеренно использует особый timestamp contract при MediaCodec queue/release; обычное преобразование desktop microseconds нарушит сопоставление кадров.

Публичный decoder helper отдаёт AHardwareBuffer через AImageReader. Для GLES нужен EGLImage/OES import и stereo crop в **два projection swapchain**. Desktop quad не заменяет игровой стереорендер. Нужны тестовая пара LEFT/RIGHT/TOP, проверка crop/размеров/ориентации/цвета и правильный pose для декодированного timestamp.

До adoption decoder helper требуется проверить и исправить source-level проблемы: leak ImageReader при teardown, завершение ожидания при ошибке startup и lease используемого AImage до окончания GPU-чтения. Удержание только AHardwareBuffer reference не запрещает producer повторно использовать allocation. Эти замечания найдены при чтении кода; crash на тестовом Quest ими не установлен. Не добавлять постоянный glFinish, CPU readback или неограниченную очередь ради обхода lifetime.

## Реально выполненная сборка

Подготовка источников и Android core из PowerShell 7:

```powershell
python scripts/fetch_alvr_source.py
./scripts/Build-AlvrClientCore.ps1 -Jobs 2
./scripts/Build-AlvrClientCore.ps1 -Component Adapter -Jobs 2
./scripts/Build-AlvrWindowsDriver.ps1 -Jobs 2
```

Скрипты читают `.local/toolchain.json`; source и target cache находятся под настроенным `workRoot`. OpenVR submodule закреплён на `4c85abcb7f7f1f02adaf3812018c99fc593bc341`: его header нужен `alvr_session/build.rs` даже для Android. Команды не запускают APK/Dashboard, не меняют driver registration и не вызывают upstream `prepare-deps` с глобальными установками.

**Android:** неизменённый client core успешно собран в release для `aarch64-linux-android`. Проверены ELF64/AArch64 и LOAD alignment 0x4000. Список фактических NEEDED записан readelf; наличие/упаковку C++ runtime определять по конкретному artifact, а не только feature name. Метаданные: `artifacts/pcvr/alvr-client-core-build.json`, вывод — `artifacts/pcvr/alvr-client-core-readelf.txt`. Сборка библиотеки не подтверждает runtime compatibility нового APK.

**Windows:** неизменённый `alvr_server_openvr` успешно собран отдельно для MSVC target без `gpl` feature. Static verification: AMD64 DLL, экспорт HmdDriverFactory, отсутствие FFmpeg/x264/x265 imports. Фактическая загрузка новой DLL, полный Dashboard/package и игровой runtime этой source build ещё не проверены. Новый driver не регистрировался и не заменял рабочий upstream baseline. Наш GNU desktop host может оставаться отдельным процессом; GNU/MSVC ABI не пересекается через сетевую границу.

**Наш адаптер 0.1.0:** финальная ARM64 release-сборка Rust library прошла после lifecycle fix. Проверены 6 geometry/time и 4 lifecycle теста, включая pause→resume до worker tick и терминальный shutdown. Источники и lockfile сопоставлены по SHA с `artifacts/pcvr/pcvr-client-build.json`, включая `src/lifecycle.rs`. Нативный APK и stereo decoder/render не создавались этим шагом; на Quest сам адаптер пока не проверен.

## Лицензии и ближайшая проверка

Собственный адаптер — MIT OR Apache-2.0; ALVR Rust crates имеют MIT declarations, но это не лицензия всех транзитивных зависимостей и assets. Нужны корректный Git revision/workspace-license inventory, notices OpenVR header и Ubuntu font из graphics, а также учёт фактически включённого native runtime. Source-built Windows non-GPL driver не следует объявлять целиком MIT или готовым к распространению только по отсутствию FFmpeg imports: NVIDIA wrapper/SDK boundary требует отдельной проверки. Подробности upstream: [ALVR_BASELINE.md](ALVR_BASELINE.md).

10 ноября в локальном прогоне SteamVR загрузил нашу Windows-сборку драйвера. Пользователь подтвердил SteamVR Home и The Lab с закрытым Dashboard, включая телепорты, звук и вибрацию. Впереди приёмка полной установки на чистой конфигурации и проверка уведомлений о зависимостях. [Результат прогона](../STATUS.md#windows-pcvr-без-dashboard), [инвентарь лицензий](PCVR_LICENSE_COLLECTION.md).

## Следующий прогон Windows-драйвера

Закреплённый драйвер создаёт `ServerCoreContext` внутри SteamVR при вызове `HmdDriverFactory`. Вход допускает отсутствие процесса Dashboard. Для прогона понадобится отдельная раскладка пакета, регистрация драйвера и состояние сопряжения под управлением OpenStreamXR Host. [Точка входа драйвера](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_openvr/src/lib.rs#L413).

После сборки выполните `./scripts/Stage-OpenVrDriver.ps1` из PowerShell 7. Скрипт готовит `artifacts/pcvr/windows/driver-preview-<sha256-prefix>` с манифестом, `bin/win64/driver_alvr_server.dll`, `bin/win64/openvr_api.dll` и лицензиями ALVR и OpenVR. Системные DLL Visual C++ x64 проверяются на месте. `stage-info.json` фиксирует SHA-256 каждого файла. Повторная подготовка проверяет уже скопированные файлы. Прогон подтвердил совпадение пяти хешей и сохранение регистрации SteamVR. [Раскладка Valve](https://github.com/ValveSoftware/openvr/blob/master/docs/Driver_API_Documentation.md).

### Локальный прогон без Dashboard

Для прогона используется отдельная сборка `-LoopbackManagement`. Патч привязывает HTTP-управление к `127.0.0.1`. Код обнаружения и поток гарнитуры идут по прежним сетевым путям. Базовая сборка остаётся отдельной. [Патч](../third_party/patches/alvr-20.14.1-management-loopback.patch), [HTTP-интерфейс upstream](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_core/src/web_server.rs#L372).

1. Из корня репозитория в PowerShell 7 подготовьте драйвер и сохраните путь в переменной `$stage`.

   ```powershell
   ./scripts/Build-AlvrWindowsDriver.ps1 -LoopbackManagement
   $stage = ./scripts/Stage-OpenVrDriver.ps1 -LoopbackManagement -PassThru
   ```

2. Вручную закройте SteamVR и ALVR Dashboard. Steam может остаться открыт. Временно активируйте подготовленный драйвер. Оба экземпляра ALVR используют имя `alvr_server`, а драйвер берёт первый зарегистрированный манифест с этим именем. [Поиск драйвера](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_io/src/openvr_drivers.rs#L44), [регистрация Valve](https://github.com/ValveSoftware/openvr/wiki/Local-Driver-Registration).

   ```powershell
   ./scripts/Set-OpenStreamXrOpenVrDriver.ps1 -Action Activate -StagePath $stage
   ```

3. Вручную запустите SteamVR через библиотеку NERVEFRAME. В том же PowerShell задайте пробный профиль AV1, 72 Гц. На Quest откройте **NERVEFRAME**, нажмите левый стик и выберите **Войти в PCVR**. Для отдельной диагностической сборки откройте **NERVEFRAME PCVR**. У единого APK своё имя в списке клиентов. Доверие выдаётся конкретному обнаруженному имени.

   ```powershell
   ./scripts/Manage-PcvrClients.ps1 -StagePath $stage -Action PreparePreview
   ./scripts/Manage-PcvrClients.ps1 -StagePath $stage
   ./scripts/Manage-PcvrClients.ps1 -StagePath $stage -Action Trust -ClientHostname '<имя из списка>'
   ```

4. Проверьте SteamVR Home, затем вручную запустите The Lab из нашей библиотеки. Нужны изображение в обоих глазах, трекинг головы, оба Touch, звук, вибрация и повторное подключение. При первом согласовании параметров может потребоваться закрыть и снова открыть SteamVR. Сохраните прежний `$stage`, в нём уже будет `session.json`. Наблюдение по Wi‑Fi ADB доступно после ручного запуска клиента. [Согласование параметров](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_core/src/connection.rs#L807).

   ```powershell
   ./scripts/Test-Quest.ps1 -Observe
   ```

5. Для возврата к прежней регистрации вручную закройте SteamVR и выполните `./scripts/Set-OpenStreamXrOpenVrDriver.ps1 -Action Restore`.

Публичные основания: [client core API](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/client_core/src/lib.rs), [decoder](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/client_core/src/video_decoder/android.rs), [OpenXR stream integration](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/client_openxr/src/stream.rs), [AV1 framing](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_openvr/cpp/alvr_server/NalParsing.cpp#L99).
