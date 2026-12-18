# GPU capture / AV1, HEVC and H.264 toolchain

Дата проверки: 2026-11-06. Это лицензированный открытый компонент, используемый как отдельный процесс. Исходники или результаты декомпиляции Virtual Desktop для этого тракта не использовались.

## Локальная установка

```powershell
python scripts/fetch_media_tools.py
```

Скрипт использует `.local/toolchain.json`, скачивает закреплённый архив в `workRoot/deps/ffmpeg`, проверяет SHA-256 и сохраняет путь в `.local/media-tools.json`. Глобальные PATH, registry и настройки пользователя не меняются. DLL из каталога `bin` должны оставаться рядом с `ffmpeg.exe`.

Закреплена сборка BtbN `autobuild-2026-11-06-12-50`, архив `ffmpeg-n9.0.2-47-gb204e94e90-win64-lgpl-shared-9.0.zip`, SHA-256 `8e83cbb02c058677319058cdbd05dfb1871bf263af4f9e8fb104199378fe78ee`. Хеш сверён с опубликованным GitHub asset digest. Метаданные, реальный вывод `-version`, `-buildconf`, `-L` и справки encoder/filter сохранены в `third_party/ffmpeg`.

FFmpeg revision: `b204e94e90fca64045e9ca7dd44c65678c7eb29e`. Build recipes revision: `c63bb308a1de656b425c132a8102f8fd5389afc5`.

Поставщик сохраняет ежедневные релизы 14 дней, а последний релиз месяца — два года. Поэтому локальный проверенный архив следует сохранять. Будущая смена версии требует обновления закреплённых URL/хеша и повторной проверки возможностей и лицензий; плавающий `latest` здесь не используется.

## Что реально проверено на RTX 4060

В коротком 120-кадровом тесте использован путь **DXGI Desktop Duplication → D3D11 texture → NVIDIA NVENC**. В журнале есть `format d3d11`, `Using input frames context`, `Loaded Nvenc version 13.1` и успешная инициализация NVENC. Фильтра `hwdownload` в тракте нет.

Native primary output: **3440×1440**. Выход: H.264 High, YUV420, level 5.2, настроенные 60 кадров/с и 40 Mbps. Кодирование 120 кадров заняло около 1,97–2,01 с. Это короткая проверка host, а не доказательство 60 FPS в шлеме, полной задержки или длительной стабильности.

Рабочие аргументы, после `ffmpeg.exe`:

```text
-hide_banner -loglevel info
-f lavfi -i ddagrab=framerate=60:draw_mouse=1:output_idx=0
-an -c:v h264_nvenc -preset p4 -tune ull -rc cbr
-b:v 40000000 -maxrate 40000000 -bufsize 2000000
-g 60 -bf 0 -rc-lookahead 0 -zerolatency 1 -delay 0 -aud 1
-fps_mode cfr -r 60 -f h264 pipe:1
```

Для теста использовались также `-frames:v 120` и собственный локальный файл вместо stdout. Размер и bitrate — настройки теста, не результат сравнения с оригиналом.

120 access units содержали 120 AUD. IDR на индексах 0 и 60 имели собственные SPS и PPS; передача параметров повторяется в текущем encoder path. Parser должен сохранять целые access units и цепочки зависимых кадров; пропуск P-кадров требует восстановления с IDR.

`-fps_mode passthrough` в этой сборке приводил к предупреждениям non-monotonic DTS; `cfr -r 60` их убрал. В коротком тесте CFR вставил две стартовые копии. `ffprobe` для raw Annex-B сообщил `r_frame_rate=120/1`, несмотря на настроенную и наблюдаемую host cadence около 60 FPS. `trace_headers` подтвердил в SPS `num_units_in_tick=1000`, `time_scale=120000`, `fixed_frame_rate_flag=1`, `frame_mbs_only_flag=1` и `pic_struct=0`: параметры соответствуют nominal progressive 60 FPS. Stream PTS/длительность берутся из собственной последовательности и выбранного frame rate; величина `r_frame_rate` не используется как доказательство FPS.

## Курсор: наблюдение пользователя и проверка

Пользователь сообщил о слабом мерцании физического курсора на ПК во время JPEG/GDI-прототипа и затем подтвердил, что при остановке этого host мерцание прекратилось. Это наблюдаемая связь с работой capture, а не доказательство конкретной причины. Прежний путь использовал `StretchBlt` с `CAPTUREBLT`; сам он не вызывал `ShowCursor`.

DXGI предоставляет положение/форму указателя вместе с кадром или отдельно. Проверенный `ddagrab` получает `GetFramePointerShape` и при `draw_mouse=1` рисует курсор в захваченном GPU-кадре; в просмотренном файле `vsrc_ddagrab.c` нет вызовов `ShowCursor` или `SetCursor`. Это не доказывает отсутствие мерцания на конкретном драйвере.

Проверка с участием пользователя: одинаковый участок рабочего стола и вид указателя; сравнить capture off, старый GDI и новый DXGI, затем DXGI с `draw_mouse=0/1`. Отдельно отметить физический курсор на мониторе и курсор в шлеме. Не менять настройки Windows, драйвера, hardware cursor или guardian для этой проверки.

В реальном AV1-сеансе 0.3 пользователь отдельно подтвердил отсутствие мерцания физического курсора при работающем DXGI capture. Полная матрица `draw_mouse=0/1` не выполнялась; конкретный внутренний механизм прежнего GDI-симптома не установлен.

## Проверка AV1 и HEVC

На том же RTX 4060 реально прошли короткие host-тесты **ddagrab D3D11 → av1_nvenc** и **ddagrab D3D11 → hevc_nvenc** при native 3440×1440 и выбранных 60 FPS. Для обоих использованы preset p4, tune ull, CBR 30 Mbps, VBV 1,5 Mbps, GOP 60, без B-кадров, lookahead 0, zerolatency 1, delay 0 и CFR 60. При спокойном рабочем столе фактический поток может быть существенно ниже настроенного bitrate. Тесты не устанавливают одинаковое качество при равном bitrate и не измеряют задержку в шлеме.

- **AV1 8-bit Main:** вывод Matroska; `-cluster_time_limit 1 -cluster_size_limit 1 -live 1 -write_crc32 0 -flush_packets 1 -f matroska pipe:1`. В отдельном 120-кадровом файле было 120 кластеров / 120 SimpleBlock, keyframe flags только на индексах 0 и 60. Cluster timecodes: 0, 17, 33, 50, 67 … 1983 ms; относительное время каждого блока в своём кластере — 0. 120 кадров были выданы примерно за 1,97 с в этом коротком прогоне. Это частота host-выдачи, не подтверждённый FPS клиента.
- **AV1 initialization:** CodecID `V_AV1`; CodecPrivate — 21 байт `810d8c000a0f0000006eeb5becf804332021a0a080`. Первые четыре байта — AV1CodecConfigurationRecord header; оставшиеся 17 — raw sequence-header OBU. Оба наблюдаемых keyframe payload начинались тем же sequence-header OBU. В текущем протоколе CONFIG передаёт полный `av1C`, который используется как Android `csd-0`; клиент отличает record от встроенного OBU и не отправляет повторный CODEC_CONFIG после format CSD. Во время проверки восстановления 0.3.1 полный 21-байтовый CONFIG подтверждён на настоящем Quest.
- **HEVC 8-bit Main, level 5.1:** вывод Annex-B, с дополнительным `-aud 1 -f hevc pipe:1`. На 120 access units: 120 AUD (NAL 35), VPS/SPS/PPS (32/33/34) и IDR (19) на индексах 0 и 60, 118 P-кадров (тип 1). Прогон занял примерно 2,11 с; частота ограничивалась возможностями короткого совместного теста, а не заявлена как стабильные 60 FPS.

Raw capture fixtures находятся только в ignored `.local`, так как содержат изображение пользовательского рабочего стола. В исходники тестов можно переносить синтетические EBML/Annex-B структуры и технические параметры, а не сами реальные кадры.

### 10-bit и GPU scaling пока не подтверждены

Наличие фильтра `scale_d3d11` в сборке не оказалось достаточным: реальные попытки преобразования BGRA → P010, BGRA → RGB10 и даже BGRA → BGRA с уменьшением разрешения завершились ошибкой создания D3D11 texture `0x80070057` до кодирования. CPU download/fallback не добавлялся. Поэтому текущий доказанный путь — native-resolution 8-bit GPU capture и encode.

`ddagrab=output_fmt=10bit:allow_fallback=1` на текущем SDR desktop успешно перешёл к 8-bit BGRA. Его успешный exit code не является доказательством 10-bit выхода. Настройки HDR/цветности Windows не менялись. Отдельная GPU-conversion реализация или проверенный alternate interop path нужны до включения Main10. Никаких преимуществ 10-bit/HDR в текущей сборке не заявляется.

## Лицензии и границы поставки

Фактический `ffmpeg -L` сообщает **LGPL-3.0-or-later**. Сборка shared, без `--enable-gpl` и `--enable-nonfree`; это не означает отсутствия индивидуальных лицензий у всех встроенных зависимостей. Rust host общается с отдельным процессом и не линкует `libav*`. FFmpeg не встраивается в APK и не добавляется в архив исходников OpenStreamXR; инструмент загружается отдельно.

В `third_party/ffmpeg` сохранены LGPLv3, включаемый ею GPLv3 и лицензия build recipes. `provenance.json` содержит ссылки на код/рецепты и SHA-256 DLL. При отдельном распространении готового FFmpeg-бандла необходимо учитывать его полный состав, notices и соответствующие исходники; эта запись не является юридическим заключением или полным аудитом всех зависимостей.

Первичные источники:

- [Релиз поставщика](https://github.com/BtbN/FFmpeg-Builds/releases/tag/autobuild-2026-11-06-12-50)
- [Варианты сборки и retention policy](https://github.com/BtbN/FFmpeg-Builds)
- [Закреплённый исходник FFmpeg](https://github.com/FFmpeg/FFmpeg/tree/b204e94e90fca64045e9ca7dd44c65678c7eb29e)
- [DXGI Desktop Duplication, Microsoft](https://learn.microsoft.com/en-us/windows/win32/direct3ddxgi/desktop-dup-api)
- [Реализация ddagrab](https://github.com/FFmpeg/FFmpeg/blob/b204e94e90fca64045e9ca7dd44c65678c7eb29e/libavfilter/vsrc_ddagrab.c)
- [Matroska Codec Mapping](https://www.matroska.org/technical/codec_specs.html#v_av1)
- [AOM AV1 Codec Configuration Record](https://aomediacodec.github.io/av1-isobmff/#av1codecconfigurationbox-syntax)
