# Версии NERVEFRAME

**NERVEFRAME** — видимое имя. OpenStreamXR сохраняется в технических идентификаторах. Номер публичной **0.1 Alpha** независим от версий компонентов. [Передача работы](HANDOFF.md) · [Результаты](STATUS.md) · [Журнал](WORKLOG.md)

| Дата | Компонент | Подтверждение и границы |
|---|---|---|
| 19.12.2026 | [0.1 Alpha 1](https://github.com/KirillSenpai/NERVEFRAME/releases/tag/v0.1.0-alpha.1) | Публичный предварительный выпуск Desktop и AR, тег `v0.1.0-alpha.1` на `60e3715`. Повторно скачаны и проверены пять файлов |
| 19.12.2026 | Quest 0.7.2 (16) | Обновлены корпус, раскладка Touch Plus и анимация нажатий. Собраны ARM64 dev и отдельный Test Channel. Пройдены проверки подписи, ABI, выравнивания 16 КБ и 23 теста UI. На устройстве не проверена |
| 16.12.2026 | Host 0.7.1 win-x64 | Панель 0.7.0, отдельная установка FFmpeg. 19 декабря проверены архив, загрузка, хэши и повторная проверка компонентов. Установка на чистом ПК открыта |
| 16.12.2026 | Quest 0.7.1 (15) | Визуальные модели вместо простых маркеров. На Quest получен FOCUSED. Пользователь отклонил посадку и раскладку кнопок |
| 15–16.12.2026 | Quest 0.7.0 (14) и Host | Работающий Desktop по LAN с кодом, восстановление сеанса и ввод. Игровой прогон этой серии пропущен |

Комплект **0.1 Alpha 1** нацелен на Desktop и AR. [Состав и установка](README.md). Пакет драйвера SteamVR в комплекте отсутствует. У обеих сборок 0.7.2 одинаковый идентификатор `org.openstreamxr.desktop` и разные сертификаты. Контрольные суммы SHA-256 ниже относятся только к конкретным файлам.

| Файл | SHA-256 |
|---|---|
| NERVEFRAME-Quest-0.7.2-arm64.apk | `2c765f7d83b35dbd9017c8a87533325d31d8c9ac7392ff69c6aa24875e743c7d` |
| NERVEFRAME-Host-0.7.1-win-x64.zip | `9a17f31e546b2031c07cbed20ea01e5cecc253ec4d8589840c07ce8305878635` |
| Локальная 0.7.2 dev | `27a4bae34833609a6520f3f0634ba975833dd1c00fb635a213fd049b4f09ee72` |

Для воспроизведения см. [Host](docs/HOST_KIT.md), [Quest](docs/QUEST_INSTALL.md) и [разработку](DEVELOPMENT.md). Ниже сохранены предыдущие срезы.

## Единая сборка Quest

0.6.4 добавляет отслеживаемые руки в Desktop и PCVR, передачу скелета и pinch/grip, отпускание ввода при смене источника, локальные жесты и собственный минимальный рисунок костей. Стандартный ключ игрового passthrough изменён на RGB 0,0,255 для синего фона контрольной сцены. Явный приватный профиль имеет приоритет. Метаданные `artifacts/nerveframe-0.6.4-build-info.json`, установка Quest 3S `artifacts/test-results/20261124T072733913Z/report.json`. ARM64, подпись и выравнивание подтверждены. В контрольной сцене OpenVR пользователь принял комнату и объекты обоими глазами, обе кисти/пальцы, выбор щипком, Touch → руки и возврат из меню Quest без застрявшего ввода. Отчёты `artifacts/test-results/20261124T072831317Z/report.json` и `artifacts/test-results/hands-0.6.4-20261124/summary.json`. Desktop-ввод руками, хват, локальные жесты и сравнительные показатели ещё не приняты. [Сценарий рук](docs/HAND_INPUT.md).

0.6.3 задаёт Rec.709 для SDR PCVR, явно включает запись sRGB в поддерживающем её GLES и один раз проверяет собственную текстуру 1×1 на GPU. Это сборка для диагностики затемнения сцены OpenVR. Метаданные `artifacts/nerveframe-0.6.3-build-info.json`, установка `artifacts/test-results/20261124T064456485Z/report.json`. Визуальное исправление фиксируется в STATUS.md после проверки.

0.6.2 добавляет игровой passthrough с маской цвета. Метаданные `artifacts/nerveframe-0.6.2-build-info.json`. Установка Quest 3S подтверждена в `artifacts/test-results/20261124T063214322Z/report.json`. [Проверка OpenVR](STATUS.md#openvr-и-игровой-passthrough-062)

| Компонент | Артефакт | SHA-256 |
|---|---|---|
| NERVEFRAME `0.6.4`, Android `versionCode 13`, `org.openstreamxr.desktop` | `artifacts/nerveframe-0.6.4-arm64-debug.apk` | `10451ec26a3dc8af14c1e5f233a63f21af277915ba2a05984eb56d72989824dd` |
| NERVEFRAME `0.6.3`, Android `versionCode 12`, `org.openstreamxr.desktop` | `artifacts/nerveframe-0.6.3-arm64-debug.apk` | `42ae62cb11984a1d46c1dfd3530a7dfb74ba2095e07953081cadb9da3d8c3c88` |
| NERVEFRAME `0.6.2`, Android `versionCode 11`, `org.openstreamxr.desktop` | `artifacts/nerveframe-0.6.2-arm64-debug.apk` | `7cc8939435bd6eb1339932c15a01dc9ba78bb4f9e225784fc2491af00a3c701d` |
| NERVEFRAME `0.6.1`, Android `versionCode 10`, `org.openstreamxr.desktop` | `artifacts/nerveframe-0.6.1-arm64-debug.apk` | `ef0dd73a8693b74505d03bfcf04400c9c31645e2a506170a0d27a7bd48ec64da` |
| NERVEFRAME `0.6.0`, Android `versionCode 9`, `org.openstreamxr.desktop` | `artifacts/nerveframe-0.6.0-arm64-debug.apk` | `088393161c945392a4b5f6a5037eca5b5173ef50250aaedbaf227196cb2286ec` |

0.6.1 добавляет приватное сохранение рабочего пространства и локальный якорь. Метаданные `artifacts/nerveframe-0.6.1-build-info.json`. Установка Quest 3S подтверждена в `artifacts/test-results/20261110T162405993Z/report.json`. [Проверка размещения](STATUS.md#сохранение-рабочего-пространства-nerveframe-061)

Локальная сборка `Build-Android.ps1 -Offline -LocalTest` с Desktop, passthrough AR и PCVR. Метаданные `artifacts/nerveframe-0.6.0-build-info.json`. Подтверждены ARM64, подпись, выравнивание ELF/ZIP, единственная точка запуска и Wi-Fi ADB-установка на Quest 3S. Отчёт `artifacts/test-results/20261110T160735471Z/report.json`. На устройстве подтверждены переход в уже запущенную The Lab, возвращение к столу, холодный запуск The Lab из AR и возвращение к столу с комнатой. [Результаты](STATUS.md#единый-apk-nerveframe-060)

## Раздельные сборки для проверки плавности

| Компонент | Артефакт | SHA-256 |
|---|---|---|
| NERVEFRAME PCVR `0.1.8`, Android `versionCode 9` | `artifacts/pcvr/quest-preview/openstreamxr-pcvr-0.1.8-arm64-debug.apk` | `72bf13ea9cd4266979632277397adce95e410fdea5b335ee420c6933a790e486` |
| NERVEFRAME PCVR `0.1.7`, Android `versionCode 8` | `artifacts/pcvr/quest-preview/openstreamxr-pcvr-0.1.7-arm64-debug.apk` | `d1d2f7b60cd6e6a3379f38f57f73abcd5dc3f5b3caacf0126f185f78bf862a32` |
| NERVEFRAME Host `0.1.0` с захватом по подключению | `artifacts/windows-host-receiver/openstreamxr-host.exe` | `a70525fc5bbb5941d8a799eca8b26ce92a19acac70421072d700b7b79569b5e0` |

PCVR 0.1.8 установлен на Quest 3S по Wi-Fi ADB, отчёт `artifacts/test-results/20261110T155150146Z/report.json`. Отчёт установки 0.1.7 сохранён в `artifacts/test-results/20261110T153840752Z/report.json`. Host развёрнут в `artifacts/windows-host/openstreamxr-host.exe`. Для этих прогонов использовался отдельный Desktop 0.5.2. [Результаты прогона](STATUS.md#плавность-pcvr-и-захват-desktop-по-подключению)

## Сборки для проверки отложенного запуска

Следующие сборки исправляют порядок, при котором The Lab стартовала до появления HMD. Они подготовлены для локальной проверки. [Причина и проверка](docs/ISSUES.md#pcvr-launch-001--игра-стартует-до-появления-гарнитуры-в-steamvr)

| Компонент | Артефакт | SHA-256 |
|---|---|---|
| NERVEFRAME Desktop `0.5.2`, Android `versionCode 8` | `artifacts/openstreamxr-desktop-0.5.2-arm64-debug.apk` | `3b670973b6a33a219d00a808f6e31ba5bce182055aa6ad121c3221dc936a1987` |
| NERVEFRAME PCVR `0.1.6`, Android `versionCode 7` | `artifacts/pcvr/quest-preview/openstreamxr-pcvr-0.1.6-arm64-debug.apk` | `a9460d19c3c15df0808c56051d70e587bc5f460cbb655c3992b096cdb3f2005f` |
| NERVEFRAME Host `0.1.0` с игровым протоколом v2 | `artifacts/game-handoff/openstreamxr-host.exe` | `8ba3a6f66b11606caa90cda9f3cef059a9e4db0fdfe4cdabc518f27ece1f72ec` |

Для этих APK подтверждены ARM64, подпись и выравнивание. Для Host прошли 29 тестов хоста и протокола. Метаданные Android находятся в `artifacts/desktop-0.5.2-build-info.json` и `artifacts/pcvr/quest-preview/build-info.json`, хоста в `artifacts/game-handoff/build-info.json`. `-GameLaunch` требует нового сеанса, чтобы создать токен готовности PCVR и конфигурацию для обоих APK. [Проверка на Quest](docs/FUNCTIONAL_ACCEPTANCE.md)

APK установлены на Quest 3S по Wi-Fi ADB. Отчёты `artifacts/test-results/20261110T152308454Z/report.json` для Desktop и `artifacts/test-results/20261110T152312073Z/report.json` для PCVR. Host прогона сохранён в `artifacts/game-handoff`.

Холодный прогон подтвердил запуск The Lab после сигнала готовности PCVR. Журнал SteamVR зафиксировал игровую сцену, пользователь увидел игру без повторного запуска с ПК. Отчёт `artifacts/test-results/20261110T152458910Z/report.json` содержит `FOCUSED` и новые кадры. [Результат прогона](STATUS.md#nerveframe-и-меню-игр-в-шлеме)

## Компоненты первого прогона и драйвер

| Компонент | Версия и идентификаторы | Где задаётся | Артефакт и проверка |
|---|---|---|---|
| **NERVEFRAME Desktop** | `0.5.1`, Android `versionCode 7`, `org.openstreamxr.desktop`. Rust crate `openstreamxr-smoke`. | [AndroidManifest.xml](AndroidManifest.xml), [Cargo.toml](Cargo.toml), [Cargo.lock](Cargo.lock). | `artifacts/openstreamxr-desktop-0.5.1-arm64-debug.apk`, `artifacts/desktop-0.5.1-build-info.json`. Сборка ARM64, подпись, ZIP 16 КиБ и установка на Quest 3S подтверждены. В `FOCUSED` открылась панель и один запрос The Lab дошёл до Steam. Обнаружен сбой порядка запуска. |
| **NERVEFRAME PCVR** | `0.1.5`, Android `versionCode 6`, `org.openstreamxr.pcvr`. Rust crate `openstreamxr-quest-pcvr`. | [AndroidManifest.xml](crates/quest-pcvr/AndroidManifest.xml), [Cargo.toml](crates/quest-pcvr/Cargo.toml), [Cargo.lock](crates/quest-pcvr/Cargo.lock). | `artifacts/pcvr/quest-preview/openstreamxr-pcvr-0.1.5-arm64-debug.apk`. ARM64, подпись, ELF/ZIP 16 КиБ и установка подтверждены. Пользователь увидел The Lab после повторного запуска при подключённом HMD. [Известный баг рецентрирования](docs/ISSUES.md#pcvr-recenter-001--синий-экран-и-возврат-звука-на-пк-при-первом-рецентрировании) |
| **NERVEFRAME Host** и библиотека Windows | Rust crate `openstreamxr-host` `0.1.0`, цель `x86_64-pc-windows-gnu`. WPF-библиотека использует тот же CLI. | [Cargo.toml](crates/windows-host/Cargo.toml), [Cargo.lock](Cargo.lock), [Open-GameLibrary.ps1](scripts/Open-GameLibrary.ps1). | Host первого прогона сохранён в `artifacts/game-handoff/first-run` вместе с `build-info.json`. Прошли 28 тестов Host и протокола, PowerShell-сценарии с имитацией ADB и хоста. WPF с новым именем проверен без показа окна. |
| **Windows OpenVR-драйвер и PCVR core** | ALVR `20.14.1`, commit `a9f6542fa507a841f40ab4f3fcb531427cd02550`. OpenVR submodule `4c85abcb7f7f1f02adaf3812018c99fc593bc341`. Rust-адаптер `openstreamxr-pcvr-client` `0.1.0`. | [Cargo.toml адаптера](crates/pcvr-client/Cargo.toml), [сборка драйвера](scripts/Build-AlvrWindowsDriver.ps1), [интеграция PCVR](docs/PCVR_INTEGRATION.md). | `artifacts/pcvr/windows-loopback/pe-verification.json`, `artifacts/pcvr/windows-loopback/driver-preview-80f4b7f46b81/bin/win64/driver_alvr_server.dll`. x64 DLL с HTTP на `127.0.0.1` проверена в SteamVR с Quest PCVR 0.1.4. |

SHA-256 сборок первого ручного прогона:

- Desktop APK `174cb71ed91f68f6c210a2093f3383ecc39902ae38ddbeacaf12bb2b7b8f74ab`. Отчёт установки `artifacts/test-results/20261110T150349429Z/report.json`.
- PCVR APK `a2c4653bda0258ca4c6562147d31f14ad5377043d431777ae8c61d6800b4f645`. Отчёт установки `artifacts/test-results/20261110T150253222Z/report.json`.
- Windows Host `c8f4e87c6d949860e2f99f0ed3b3a3022f591ffa520023d6b4e287ce05d38b68`.
- Windows OpenVR loopback DLL `80f4b7f46b819c7ac3930ce17d74cd2edc492056ba50e81de594b8a2e04b7b4e`.

Отчёты установки обоих APK фиксируют `installed=true`. Ручной запуск и FOCUSED описаны в [STATUS.md](STATUS.md#nerveframe-и-меню-игр-в-шлеме). У PCVR осталось три пробела в уведомлениях зависимостей (`hexf-parse`, `oboe`, `oboe-sys`). `-LocalTest` предназначен для внутренней проверки. [Функциональная приёмка](docs/FUNCTIONAL_ACCEPTANCE.md) · [Лицензии PCVR](docs/PCVR_LICENSE_COLLECTION.md)

## Ключевые проверенные этапы

- **Smoke и Desktop 0.2.0**. Стереоскопический Rust/OpenXR smoke test на Quest 3S. Desktop передал рабочий стол через Wi‑Fi ADB и восстановился после перезапуска хоста.
- **Desktop 0.3.0–0.3.1**. Аппаратный DXGI → NVENC AV1 → MediaCodec, 3440×1440. В 0.3.1 полноразмерный OpenXR quad, проверка изображения, трекинга и возврата из меню Meta. Короткие счётчики декодера и захвата кадра относятся к отдельным этапам видеотракта.
- **Desktop 0.4.0–0.5.0**. В шлеме проверены размещение экрана, head follow, мышь, прокрутка и безопасное отпускание ввода. В 0.5.0 подтверждены AR passthrough, переключение VR/AR и клавиатура EN/RU.
- **PCVR 0.1.0–0.1.4**. Исправлены старт при запросе микрофона, сбой первого кадра, повторное создание декодера AV1 и некорректные команды вибрации. Через 0.1.4 пользователь проверил SteamVR Home и The Lab, оба Touch, телепорты, звук и вибрацию с нашей loopback-сборкой Windows-драйвера при закрытом официальном ALVR Dashboard. Зафиксированы AV1, 2144×2240 на глаз и 72 Гц. Чистая установка без ALVR и длительная стабильность ещё в плане. [Статус PCVR](STATUS.md#windows-pcvr-без-dashboard)
- **Отдельный базовый прогон ALVR**. Официальный ALVR 20.14.1, SteamVR `2.18.4` build `25998080`, The Lab build `7242747`, Quest 3S. Это зафиксированные версии тестового окружения. [Базовый прогон](docs/ALVR_BASELINE.md)

## Сборка и смена версии

Сборки выполняются из корня в PowerShell 7. В текущих отчётах Desktop и Host указан `rustc 1.99.1`. Android использует JDK 17, SDK Platform 34, Build Tools 35.0.0, NDK `26.3.11579264`, ARM64 target и OpenXR loader `1.1.65`. Windows Host использует GNU linker. Для DXGI/NVENC нужен внешний FFmpeg из проверенного набора. Машинные пути и данные подключения хранятся в игнорируемой `.local`. [Подготовка инструментов](README.md#сборка) · [Медиатулчейн](docs/MEDIA_TOOLCHAIN.md)

1. Для новой сборки Android обновите `versionName` и увеличьте `versionCode` в её манифесте. Синхронизируйте версию соответствующего crate в его `Cargo.toml` и запись в `Cargo.lock`. Для новой версии Host синхронизируйте запись в корневом lockfile. При смене имени сохраняйте `org.openstreamxr.desktop`, `org.openstreamxr.pcvr`, подпись совместимого обновления и внутренние имена библиотек. Обновите пути по умолчанию в [Test-Quest.ps1](scripts/Test-Quest.ps1).
2. Выполните сборку нужных компонентов. Сохраните новые SHA-256, метаданные и результаты проверок в этом журнале. Изменение ALVR/OpenVR pin требует отдельной проверки совместимости клиента и драйвера, производительности и уведомлений зависимостей.

   ```powershell
   ./scripts/Build-Android.ps1 -Offline -LocalTest
   ./scripts/Build-Host.ps1
   ./scripts/Build-QuestPcvr.ps1 -Offline -LocalTest
   ./scripts/Build-AlvrWindowsDriver.ps1 -LoopbackManagement
   ./scripts/Stage-OpenVrDriver.ps1 -LoopbackManagement
   ```

3. После проверки подписи и выравнивания установите нужную сборку через `Test-Quest.ps1 -PackageName <package> -ApkPath <apk> -Install`. Пользователь вручную открывает приложения, затем записываются FOCUSED, реальные кадры, стерео, трекинг и ввод по изменённым сценариям. Отмечайте, что проверено на устройстве, и сохраняйте ограничения отдельно от номера версии. [Функциональная приёмка](docs/FUNCTIONAL_ACCEPTANCE.md)
