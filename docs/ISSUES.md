# Observed issues

## TOUCH-001 — наклон рукоятки и раскладка Touch Plus

В 0.7.1 на Quest 3S пользователь сообщил о неверном положении в руке и положении кнопок. В процедурном VBO 0.7.2 исправлены оси, смещения корпуса и взаимное расположение стиков, триггеров и A/B, X/Y. Ориентиром при проверке расположения элементов служил [открытый профиль Immersive Web](https://github.com/immersive-web/webxr-input-profiles/tree/f4992299601614adbfefd398dc8e281556bb7444/packages/assets/profiles/meta-quest-touch-plus). Геометрия строится собственным кодом. В регрессионном тесте проверяются координаты в пространстве хвата. Открыто до ручной проверки на Quest 3S в обеих руках, в том числе с поворотом кистей и нажатием каждой кнопки.

## PCVR-COLOR-001 — затемнение сцены вместе с интерфейсом

24 ноября 2026 года на NERVEFRAME 0.6.2 пользователь открыл контрольную сцену OpenVR через SteamVR и сообщил, что всё изображение, включая интерфейс, слишком тёмное. Сравнение с монитором не получено, зеркало игры выключено. В 0.6.2 passthrough ещё не был включён. В том же прогоне растут стереокадры в `FOCUSED`.

Проверка кода показала совпадение SDR sRGB-преобразования с закреплённым ALVR при gamma 1. Для локализации 0.6.3 задаёт Rec.709 и добавляет проверку записи контрольного линейного серого в отдельную sRGB-текстуру на Adreno. Ожидаемый readback около 128 из 255. Для реального swapchain журналируется цветовое кодирование и состояние записи sRGB.

На Quest 3S в 0.6.3 GPU вернул `[127,127,127,255]` до и после явного включения sRGB. Состояние записи изначально включено, кодирование пробного и фактического вложения `SRGB`, ошибок GL нет. Применён Rec.709, согласован AV1 2144×2240 на глаз при 72 Гц и gamma 1. Новые стереокадры продолжаются в `FOCUSED`. Журнал `artifacts/test-results/pcvr-color-0.6.3-20261124T064532583Z/logcat.txt`. Пользователь подтвердил нормальную яркость. Отключённая запись sRGB в этом запуске не подтвердилась, влияние каждого из изменений отдельно не изолировано.

## PCVR-QUALITY-001 — блоки сжатия и ступенчатые контуры в OpenVR

24 ноября пользователь сообщил о них в 0.6.3 после проверки яркости. При 2144×2240 на глаз, AV1 и 72 Гц фактический битрейт около 30 Мбит/с. Текущий NVENC preset P1. В контрольной сцене `msaaLevel=0`. Шлем подключён к Wi-Fi 6 с сильным сигналом, ПК по Gigabit Ethernet. Это кандидаты для раздельных тестов качества, причина каждого видимого дефекта ещё не изолирована.

Первое сравнение повышает только битрейт до 80 Мбит/с. Разрешение остаётся прежним. Отдельно проверяется MSAA в игре и явный выбор меньшего рендера для тяжёлой сцены. Профиль рендера не должен молча менять битрейт или частоту. Нельзя считать снижение разрешения улучшением качества при сравнении с референсом.

Пользователь поднял битрейт до 80 Мбит/с, сохранение подтверждено чтением драйвера, улучшения не заметил. MSAA 2X, по его оценке, немного помогло контурам, но всё меню оставалось нечитаемым. Он связал ухудшение с предыдущей работой над затемнением. Прямой откат на подписанную 0.6.2 в той же сцене без перезапуска игры не изменил пикселизацию.

Журнал рендера объяснил низкую детализацию. При запуске разрешение составляло 2144×2240 на глаз с масштабом 1. После пересоздания текстур при использовании DLSS базовый кадр уменьшился до 635×663 на глаз при масштабе 0,296, суммарно до 1270×663. Ранее на вход DLSS поступало всего 423×442 или 488×510 на глаз. Отключение Super Resolution в работающей игре не вернуло исходное разрешение. Перед перезапуском игры проверили, что эта функция отключена. Откат клиента зафиксирован в `artifacts/test-results/openvr-ab-20261124/downgrade-0.6.2.json`. В предыдущей проверке The Lab такой проблемы не наблюдали.

После нового запуска журнал показал масштаб 1 и 2144×2240 на глаз, суммарно 4288×2240. Пользователь подтвердил возвращение чёткости. Свидетельство в `artifacts/test-results/openvr-ab-20261124/source-after-openvr-restart.txt`. Это подтверждает восстановление исходного рендера. Совместимость при повторных переключениях DLSS остаётся отдельной проверкой.

## PCVR-COLOR-002 — затемнение при апскейлинге DLSS

Пользователь уточнил сценарий 24 ноября. DLAA имеет нормальную гамму, режимы качества DLSS с уменьшением рендера темнеют. Ранее этот режим работал через Virtual Desktop и SteamVR. Считаем это требованием совместимости NERVEFRAME.

В журнале рендера исходная текстура имела `colour=Auto`, `fmt=27` (RGBA8 TYPELESS), а текстура на выходе DLSS `colour=Auto`, `fmt=9` (RGBA16 TYPELESS). По контракту OpenVR Auto трактует 8-битный источник как gamma, прочие форматы как linear. В закреплённом драйвере ALVR SDR-ветка дополнительно декодирует sRGB для non-SRGB входа. Это кандидат на повторное преобразование линейной текстуры. Фактический тип shared texture со стороны драйвера ещё не записан. [OpenVR](https://github.com/ValveSoftware/openvr/blob/master/headers/openvr.h), [DXGI](https://learn.microsoft.com/en-us/windows/win32/api/dxgiformat/ne-dxgiformat-dxgi_format)

Добавлен диагностический `Manage-PcvrClients -Action ConfigureColor -InputColorMode Linear`, который включает существующий `force_hdr_srgb_correction` при отключённом HDR. Режим `Automatic` возвращает false. Изменение перечитывается при новом PCVR-соединении, действует на драйвер в целом и не меняет битрейт, разрешение или encoding gamma. Парсер и шесть изолированных проверок прошли. Пользователь сохранил Linear, активный `openvr_config` содержит true.

После выбора Linear и перезапуска SteamVR и игры пользователь сравнил DLAA с DLSS Quality и подтвердил одинаковую нормальную гамму. Результат зафиксирован в `artifacts/test-results/openvr-linear-input-20261124/settings.json`. В этом сценарии обход затемнения принят на Quest 3S. Автоматическое определение цветового пространства источника не реализовано; Linear остаётся ручной глобальной настройкой драйвера. Другие игры, остальные режимы DLSS и повторные переключения в длительном сеансе с этой настройкой отдельно не проверены. Точный формат shared texture по-прежнему не записан, поэтому это принятие поведения, а не доказательство единственной причины затемнения.

## PCVR-PACING-001 — редкие микроглитчи на всём поле зрения

10 ноября 2026 года пользователь заметил их в The Lab на Quest 3S и PCVR 0.1.6. В этот момент ПК одновременно кодировал PCVR 4288×2240 и рабочий стол 3440×1440. Desktop выдавал примерно 60 кадров/с, хотя его счётчик отправленных кадров стоял. В журнале SteamVR были эпизоды `AcquireSync FAILED with WAIT_TIMEOUT`.

Пользователь остановил только Desktop-сеанс и продолжил в той же сцене. NVIDIA показала одну сессию NVENC вместо двух, загрузка блока кодирования в наблюдениях составила 53% до и 34% после. Сначала пользователь не заметил артефакта, затем он повторился. По описанию всё изображение «бьётся» почти мгновенно. Короткие окна до и после дали следующие показатели телеметрии ALVR.

| Метрика | Два кодировщика | Только PCVR |
|---|---:|---:|
| Максимальное время кодирования | 25,47 мс | 13,20 мс |
| Медианное время кодирования | 9,70 мс | 10,22 мс |
| Минимум серверной оценки FPS | 47,95 | 63,78 |
| Максимальное время игры | 78,31 мс | 41,07 мс |

Это два окна около 24 секунд без контрольной записи видимого артефакта. Данные поддерживают гипотезу о конкуренции за ресурсы ПК. Оценки очереди декодера изменились неоднозначно. Серверный счётчик потерь оставался нулевым, но закреплённый клиент запрашивает IDR по другой ветке, поэтому этот счётчик не исключает потери UDP. [Статистика закреплённой версии](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_core/src/statistics.rs#L188-L295), [приём видеопакетов](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/client_core/src/connection.rs#L329-L366)

Host теперь включает Desktop NVENC после аутентификации видеоклиента и завершает захват при отключении. В PCVR 0.1.7 сетевой callback больше не отклоняет доступный сжатый кадр из-за столкновения с блокировкой, а рендер проверяет активную ревизию без этой блокировки. Счётчики `PCVR pipeline` отдельно показывают отказы очереди, метки времени, выходы декодера и захват SurfaceTexture. Редкие артефакты и их точная причина остаются открытыми. Следующая проверка включает возврат к Desktop после PCVR.

## PCVR-DECODER-001 — коричневый экран после зависания декодера

10 ноября в 20:40:22 PCVR 0.1.7 на Quest 3S записал `PCVR decoder stalled`. Декодированные кадры и новые стереопары перестали прибавляться, хотя OpenXR остался в `FOCUSED`. Клиент завершил поток, The Lab и SteamVR остались запущены. Desktop-хост к этому моменту был выключен более шести минут. В окне сбоя нет события смены `STAGE`. Сохранённый журнал `artifacts/test-results/pcvr-fault-20261110T154054543Z/logcat.txt`.

Перед остановкой разница между принятыми AU и выходами декодера доросла до 36. Это соответствует сумме лимита меток MediaCodec, одного пакета у worker и очереди из трёх пакетов. Зафиксированы 68 отклонённых повторных или уменьшившихся меток и 10 отказов полной очереди. Все 4788 отправленных на поверхность кадров были захвачены SurfaceTexture. Накопление старых соответствий PTS согласуется с журналом, но их число в 0.1.7 не измерялось напрямую.

В 0.1.8 для каждого изображения используется отдельная возрастающая метка MediaCodec и SurfaceTexture. Исходная метка ALVR остаётся ключом позы и статистики. При новом выходе очищаются прежние соответствия, запоздавший выход не заменяет уже показанную позу. Сторожевой таймер отсчитывает ожидание при наличии работы. После одного срабатывания клиент автоматически переподключается в текущем сеансе OpenXR. Повторное зависание оставляет ошибку видимой. Проверка длительной игры и восстановления остаётся открытой.

Первый прогон 0.1.8 в The Lab прошёл точку прежнего зависания и продолжился около 145 секунд. Клиент принимал повторные метки и очищал старые соответствия. Пользователь подтвердил нормальную игру. Сценарий реального повторного зависания с автоматическим восстановлением ещё предстоит проверить. [Результаты](../STATUS.md#плавность-pcvr-и-захват-desktop-по-подключению)

## PCVR-LAUNCH-001 — игра стартует до появления гарнитуры в SteamVR

10 ноября 2026 года на Quest 3S панель NERVEFRAME Desktop 0.5.1 показала `Ready` и приняла один запуск The Lab. Steam запустил процесс игры в 20:11:07. В 20:11:34 SteamVR отклонил подключение The Lab с `VRInitError_Init_HmdNotFound`, а HMD активировался в 20:11:41 после ручного перехода в NERVEFRAME PCVR 0.1.5. Пользователь видел SteamVR вместо игры.

Обход подтверждён пользователем. Оставить NERVEFRAME PCVR и SteamVR открытыми, остановить и повторно запустить The Lab в Steam. Для исправления панель должна отложить запуск игры до первой успешно поданной стереопары в `FOCUSED`. Приёмка с холодного запуска SteamVR включает единственный запрос из панели, переключение в PCVR и появление The Lab без повторного запуска.

Исправление установлено в Desktop 0.5.2 и PCVR 0.1.6. Хост хранит один запрос до 90 секунд, принимает сигнал готовности с отдельным токеном и расходует запрос до вызова Steam. Тесты покрыли таймаут и повторное подтверждение. В холодном прогоне журналы подтвердили один запуск после `PcvrReady`, а пользователь увидел The Lab без повторного запуска с ПК. Переподключение не повторило запуск. Сценарий первого запуска принят. [Отчёт прогона](../STATUS.md#nerveframe-и-меню-игр-в-шлеме)

## PCVR-RECENTER-001 — синий экран и возврат звука на ПК при первом рецентрировании

10 ноября 2026 года пользователь сообщил о кратком синем экране в NERVEFRAME PCVR 0.1.5 на Quest 3S при первом рецентрировании удержанием кнопки Meta в The Lab. В этот момент звук переключился обратно на ПК. Длительность и возврат звука в шлем не подтверждены отдельным замером.

В PCVR обработчик `ReferenceSpaceChangePending` для `STAGE` останавливает поток и историю поз, ждёт `change_time` и запрашивает возобновление. Это первая ветка для проверки. Нужна привязка событий пространства, жизненного цикла, аудиомаршрута Windows и первых новых стереокадров к одному воспроизведению. [Цикл OpenXR](../crates/quest-pcvr/src/lib.rs)

В 0.1.7 смена `STAGE` сохраняет поток и декодер. На границе `change_time` клиент переносит сохранённую стереопару в новые координаты при пригодной позе события. Поздние кадры из старой системы координат отбрасываются. При недоступном преобразовании показывается фон ожидания до свежего кадра. Прошли пять тестов границы и преобразования. [Правила события OpenXR](https://registry.khronos.org/OpenXR/specs/1.1/man/html/XrEventDataReferenceSpaceChangePending.html)

В первом прогоне 0.1.8 пользователь дважды удержал Meta и подтвердил, что изображение и звук оба раза остались в шлеме. Сохранённый фрагмент показывает ту же ревизию и новые кадры. Событие `STAGE` в этом фрагменте не зафиксировано. Отдельно остаются проверка преобразования при подтверждённом событии `STAGE` и возврат из обычного системного меню. [Результаты](../STATUS.md#плавность-pcvr-и-захват-desktop-по-подключению)

## PCVR-START-001 — вылет PCVR Preview 0.1.0 при запуске на Quest 3S

В двух запусках журнал Android зафиксировал `NoSuchMethodError` для `Application.requestPermissions`. ALVR 20.14.1 берёт Android-контекст из `ndk-context` и вызывает `Activity.requestPermissions` для микрофона. Выбранная нами `android-activity` 0.6.1 помещает туда `Application`. Падение произошло до игрового подключения. Журнал хранится в `artifacts/test-results/pcvr-crash-20261109T181108Z/crash.log`.

В PCVR Preview 0.1.1 закрепили `android-activity` 0.6.0 из lockfile ALVR 20.14.1. В этой версии NativeActivity передаёт в `ndk-context` ссылку на Activity и управляет её временем жизни. Проверка исправления требует повторного ручного запуска и журнала OpenXR. [Исходник NativeActivity 0.6.0](https://github.com/rust-mobile/android-activity/blob/v0.6.0/android-activity/src/native_activity/glue.rs#L789-L835).

## PCVR-RENDER-001 — вылет в Adreno при первом кадре ожидания

PCVR Preview 0.1.1 дошёл до отрисовки первого кадра ожидания. Tombstone указал на `SIGSEGV` в `libGLESv2_adreno.so`. Адрес `0x292620` установленного ELF соответствует вызову `glFlush` в `Renderer::draw`. Перед вызовом PCVR отсоединял цветовую текстуру от framebuffer, в отличие от проверенного desktop. Журнал сохранён в `artifacts/test-results/pcvr-adreno-0.1.1/crash.log`.

В 0.1.2 отправляем команды с сохранённым color attachment. Следующий кадр назначает свою полученную от OpenXR текстуру. На Quest 3S 0.1.2 достиг FOCUSED, счётчик рендера рос, пользователь увидел синий фон ожидания. Оба стартовых падения в этом запуске не повторились. Отчёт `artifacts/test-results/20261109T181847510Z/report.json` фиксирует рендер и ноль игровых кадров.

## PCVR-STREAM-001 — синий фон после подключения ALVR

ALVR принял доверие к новому клиенту. На 0.1.2 журнал зафиксировал 207 одинаковых событий AV1 DecoderConfig, повторные запуски `c2.qti.av1.decoder.low_latency` и ноль декодированных кадров. Закрытый вход вызывает в ALVR запрос ключевого кадра, сервер повторяет конфигурацию, клиент сбрасывает декодер ещё раз. Журнал `artifacts/test-results/pcvr-stream-0.1.2/logcat.txt`.

В 0.1.3 одна конфигурация действует в пределах `StreamId`. Повтор тех же кодека и CSD оставляет готовность декодера прежней. Новый поток принимает конфигурацию заново. Изменение CSD в текущем потоке завершает его с явным сообщением и требует переподключения. [Обработка IDR в ALVR 20.14.1](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_core/src/connection.rs#L1198-L1206).

На Quest 3S 0.1.3 подтвердил аппаратное декодирование AV1 и рост счётчика уникальных стереокадров. Пользователь подтвердил изображение в обоих глазах и оба Touch в SteamVR Home. [Запись проверки](../STATUS.md#локальные-сборки-для-следующей-проверки-quest-3s).

## PCVR-HAPTICS-001 — коричневый фон после телепортации в The Lab

Пользователь видел и запустил The Lab через 0.1.3, затем после телепортации в хабе получил коричневый фон. В 23:23:42 журнал Quest записал `PCVR adapter fault: invalid haptics event ignored`. Через несколько секунд ALVR перешёл в Disconnected. OpenXR остался в FOCUSED, `decoded=7653` и `unique_stereo=7519` перестали расти. Причина остановки в нашем коде: некорректный импульс вибрации поднимал фатальный `Event::Fault`. Какое именно поле оказалось вне диапазона, старый журнал не сохранил. Доказательство `artifacts/test-results/pcvr-teleport-0.1.3/logcat.txt`.

В 0.1.4 конечная амплитуда ограничена диапазоном OpenXR, отрицательная частота переводится в выбор частоты рантаймом, неподходящие импульсы пропускаются. Пульсы вибрации оставляют место для событий управления потоком даже при заполнении очереди. Пользователь повторил несколько телепортов в хабе The Lab на Quest 3S и подтвердил, что игра продолжилась. Журнал после ответа подтверждает новые стереокадры в том же процессе. [Результат проверки](../STATUS.md#локальные-сборки-для-следующей-проверки-quest-3s).

## CURSOR-001 — physical PC cursor flicker while the v0.2 sender runs

Reported by the user on 2026-11-06: the cursor on the physical PC monitor flickers slightly while the desktop prototype runs.

Controlled observation: the project's GDI/JPEG host was stopped and its tunnel removed. The user confirmed that the flicker disappeared. This associates the symptom with the running capture pipeline; it does not isolate a particular GDI call, driver behavior or compositor interaction as the proven cause.

Replacement: DXGI/DDAGrab GPU capture is active in the v0.3 AV1 session. The user moved the physical PC pointer while this sender ran and confirmed on 2026-11-06: “Мерцания больше нет”. No global cursor visibility setting was changed.

Acceptance:

- Move the physical pointer over normal windows while the new stream is active: no visible physical-monitor flicker.
- The pointer in the video is visible exactly once and follows movement correctly.
- Stop and restart the new stream to compare behavior.
- Keep capture-cursor behavior separate from remote mouse input; remote Windows input is not implemented yet.

Status: physical-monitor flicker resolved in the user's short replacement-path check. Original GDI root cause remains unisolated. Exactly-once pointer appearance in VR and longer-duration checks are not yet independently confirmed.

## IMAGE-001 — poor/shimmering desktop quality and low FPS in v0.2

The user confirmed visible/updated desktop and no freezes, but rejected image quality and smoothness. The v0.2 test uses downscaled 1280×536 JPEG frames with a 15 FPS cap. GPU capture, hardware video and sampling quality are the next acceptance scope; prior connectivity success does not close this issue.

Update, v0.3 first hardware AV1 session: native 3440×1440 reaches the actual Qualcomm hardware decoder at approximately 60 output frames/s in a sampled interval. The user subsequently confirmed approximately 60 FPS subjectively, while image quality remains unacceptable. The initial fixed 2.5 m-wide screen at 2 m is rasterized into a small part of a 1680×1760 per-eye projection image with LINEAR-only external texture filtering. Source resolution, decoder rate, screen angular size and compositor sampling must be evaluated separately. Do not close the quality issue based on codec selection or encoder throughput.

Update, v0.3.1: a source-resolution OpenXR quad replaces the intermediate eye-buffer video rasterization; right-stick distance is adjustable. The user confirmed “все ок, изображение кайф” and subsequent lifecycle/tracking/zoom checks passed. The original poor-image symptom is resolved in this short subjective check. Controlled text-quality/frame-pacing comparison and sustained tests remain open; this is not reference-product parity acceptance.

## STREAM-001 — periodic hardware-video reconnection

The first AV1 headset session logs repeated Windows socket error 10035 on the host and new decoder generations on the client. Recovery succeeds, but this is not acceptable stable delivery. Explicit accepted-socket mode and bounded partial-write handling are being corrected. Preserve predictive frame dependencies; a slow client must resume from configuration and an independent keyframe. Validate the actual updated executable and headset client together after rebuilding.

Update: explicit blocking authentication followed by nonblocking send/WSAPoll and an absolute per-packet deadline is implemented. Three real TCP backpressure tests and a GPU AV1 timeout/reconnect test passed. The updated headset session had zero disconnects/resets in a 20-second observed window; a deliberate host/tunnel restart recovered in the same Android process and was confirmed by the user. Long-duration acceptance remains open.

## ALVR-INPUT-001 — no visible controllers during the first PCVR baseline

Environment: unchanged upstream ALVR 20.14.1, Quest 3S, SteamVR 2.18.4/build 25998080 and The Lab/build 7242747. This is a separate upstream baseline, not an OpenStreamXR PCVR implementation.

The user could see the running game but could not start because controllers/hands were absent. Both physical Touch controllers worked in the Quest system menu. Read-only configuration inspection found Controllers and Tracked enabled, Quest2Touch emulation, and separate skeletal-hand trackers enabled. SteamVR registered an HMD, two Touch devices and two additional skeletal-hand devices. Initial The Lab legacy-input messages included a container timeout/invalid roles, but later Touch bindings loaded successfully; do not diagnose missing bindings from the transient startup messages alone.

The proposed manual test was to disable only `SteamVR Input 2.0` under Hand Skeleton and fully restart SteamVR. The user replied **“работает”**, then explicitly confirmed **“Да, в The Lab уже играю”** with both controllers/actions working. However, the actual after-snapshot still has `steamvr_input_2_0=true`, Hand Skeleton enabled and `use_separate_hand_trackers=true`; the fresh driver startup still registered the additional skeletal pair. Therefore the proposed setting change is not verified and must not be credited as the fix. Recovery followed the troubleshooting sequence, but the cause remains unresolved; restart, wake/focus changes and initial input initialization have not been isolated.

The equivalent visible preset in this pin is **Settings → Presets → Hand tracking interaction → Disabled**. For the observed starting settings it disables `steamvr_input_2_0` while preserving Controllers, Quest2Touch and Hand Skeleton. The setting is marked `steamvr-restart`; an ordinary stream reconnect does not rebuild registered driver devices. Sources: [preset](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/dashboard/src/dashboard/components/settings_controls/presets/builtin_schema.rs#L365), [settings/restart flag](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/session/src/settings.rs#L1063), [device registration](https://github.com/alvr-org/ALVR/blob/v20.14.1/alvr/server_openvr/cpp/alvr_server/alvr_server.cpp#L229).

Before/after configuration, current driver startup and actual interactive controller behavior must be recorded independently. The observed working configuration retains Input 2.0 and the additional hand pair. Do not change this accepted baseline merely to match the unconfirmed hypothesis, or enable gesture emulation/change the Touch profile as an unmeasured addition. Preserve this as a recovered initial-input issue whose root cause is still open.
