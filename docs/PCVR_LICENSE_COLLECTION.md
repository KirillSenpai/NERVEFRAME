# Лицензии экспериментального PCVR-адаптера

## Сборка для Quest

```powershell
./scripts/Build-QuestPcvr.ps1 -Offline -LocalTest
```

Сборщик использует отдельный lockfile и обновляет инвентарь в `artifacts/pcvr/quest-preview/notice-inventory` по `cargo metadata --filter-platform aarch64-linux-android`. Список из 191 Cargo-зависимости включает зависимости сборки и процедурные макросы. Поставляемые динамические библиотеки и их ELF `NEEDED` записаны отдельно в `build-info.json`. Записи Windows OpenVR находятся в инвентаре сервера и полном графе адаптера.

Для первого заполнения кэша уведомлений запустите сборщик с `-FetchMissingNotices -LocalTest`. Повторная сборка с `-Offline` проверяет хеши сохранённых текстов. В APK включаются файлы из текущего инвентаря с проверенными хешами. Сборка использует локальную отладочную подпись. Ключ `-LocalTest` позволяет собрать APK при пробелах инвентаря для проверки на устройстве.

## Стандартные тексты для трёх пакетов

16 декабря 2026 года в отдельном каталоге `artifacts/standard-notices-20261216` проверен граф единой сборки Quest для ARM64. Из 226 зависимостей Cargo и OpenXR Loader 1.1.65 все получили записи в инвентаре, список `missing_license_texts` пуст. Проверка касается состава уведомлений. Для уже собранного APK требуется отдельная проверка содержимого или пересборка.

В трёх архивах и соответствующих закреплённых ревизиях авторы указали лицензию в манифесте без отдельного файла текста лицензии пакета. Для этих версий NERVEFRAME отдельно приложил тексты с официальных сайтов.

| Пакет | Автор по Cargo.toml | Стандартный текст | Исходники |
|---|---|---|---|
| hexf-parse 0.2.1 | Kang Seonghoon | [CC0-1.0](https://creativecommons.org/publicdomain/zero/1.0/legalcode.txt) | [hexf](https://github.com/lifthrasiir/hexf/tree/4225763d744183d720f575ae96d04161b4d08ea0) |
| oboe 0.6.1 | K. | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0.txt) | [oboe-rs](https://github.com/katyo/oboe-rs/tree/7ea2b9b3bc9cdfa9ed4cbfeafdcafb47b3fac4e7) |
| oboe-sys 0.6.1 | K. | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0.txt) | [oboe-rs/sys](https://github.com/katyo/oboe-rs/tree/7ea2b9b3bc9cdfa9ed4cbfeafdcafb47b3fac4e7/sys) |

Коллектор использует [проверенные источники и SHA-256](../third_party/standard-licenses/provenance.json). Для проверки нужны Python 3.11+ и исходные архивы `.crate` в обычном кэше Cargo. Скрипт проверяет идентичность источника crates.io, версию, контрольную сумму архива, совпадение `Cargo.toml` и `.cargo_vcs_info.json` с архивом, авторов, декларацию лицензии и хеш текста. Контрольные суммы архивов дополнительно сверяются с `Cargo.lock` в тестах. При несовпадении коллектор возвращает код 2 и указывает пакет в списке пробелов. Для иных версий автоматическая подстановка отсутствует.

В `third_party/dependencies.json` поле `standard_license_provenance` указывает происхождение текста и отсутствие отдельного авторского файла. В каталоге `standard/` каждого пакета находятся неизменённый официальный текст и `CREDITS.txt`, составленный NERVEFRAME по данным архива. APK получает обе записи при обработке инвентаря.

У поставляемых исходников Google Oboe своя проверенная копия LICENSE. Все 140 файлов в подкаталоге `oboe/` архива `oboe-sys` сверены с Git-объектами подмодуля `86165b8249bc22b9ef70b69e20323244b6f08d88`. [Исходная лицензия Google Oboe](https://github.com/google/oboe/blob/86165b8249bc22b9ef70b69e20323244b6f08d88/LICENSE) и [хеши исходников и уведомления](../third_party/oboe-vendor/provenance.json).

## Полный инвентарь адаптера

`scripts/collect_licenses.py` читает подготовленный Cargo metadata JSON, исходники и OpenXR loader AAR. Он не запускает Cargo, Git, APK или приложения. Stable inventory рабочего desktop и отдельный inventory адаптера сохраняются раздельно.

Для уже подготовленных metadata и AAR:

```text
python scripts/collect_licenses.py --metadata <pcvr-metadata.json> --loader-aar <loader.aar> --project-root artifacts/pcvr/license-inventory --external-notice-manifest third_party/alvr-build-inputs/provenance.json
```

Результат этой команды: `artifacts/pcvr/license-inventory/third_party/dependencies.json`, тексты notices рядом и `artifacts/pcvr/license-inventory/THIRD_PARTY.md`. Root `third_party` и `THIRD_PARTY.md` при таком `--project-root` не перезаписываются. Для проверки TOML inheritance нужен Python 3.11+; без него непроверенное наследование остаётся в `missing_license_texts`. `--fetch-missing` относится только к прежнему registry-пути с точным `.cargo_vcs_info` revision.

## Что подтверждается

- Registry dependencies сохраняют прежние `published crate archive`, crates.io URL и upstream revision notices.
- Git dependencies имеют отдельные каталоги и provenance. Полный commit из Cargo `source` должен совпасть с HEAD реального checkout, прочитанным из `.git/HEAD` или ref/packed-refs. Несовпадение остаётся в `missing_license_texts`; Git source не объявляется опубликованным crate archive.
- Path dependencies помечаются как локальные, без фиктивного crates.io URL и без утверждения о совпадении с отсутствующим Cargo Git revision.
- Для fallback на workspace MIT проверяются явное `package.license.workspace = true`, membership, совпадающее workspace/metadata `MIT` и полный стандартный MIT grant/disclaimer в корневом notice. Сохраняются хеши обоих Cargo manifests и неизменённый текст. Одних SPDX-строки, названия LICENSE или соседнего root-файла недостаточно.
- Индивидуальные notices, включая `LICENSE-Valve`, сохраняются независимо от наследуемого MIT. Проверка HEAD и хешей notices не проверяет отсутствие uncommitted изменений или целостность всего source tree.

## Известные внешние материалы ALVR 20.14.1

Применяется к проверенному ALVR commit `a9f6542fa507a841f40ab4f3fcb531427cd02550`.

| Материал | Установлено из публичного исходника/файла | Пробел автоматизации |
| --- | --- | --- |
| `alvr/graphics/resources/Ubuntu-Medium.ttf` | [Lobby включает font через include_bytes](https://github.com/alvr-org/ALVR/blob/a9f6542fa507a841f40ab4f3fcb531427cd02550/alvr/graphics/src/lobby.rs#L329). Name table самого font: Copyright 2011 Canonical Ltd., Ubuntu Font Licence 1.0, версия 0.83. SHA-256: `0d685f51c3bc394f02c8c218565ba423972cfb35c2542871e0a4ac0c3a0c16a6`. | Cargo/workspace MIT не заменяет font licence. Полный UFL1.0 текст отдельно сохранён из [официального google/fonts pinned file](https://github.com/google/fonts/blob/90abd17b4f97671435798b6147b698aa9087612f/ufl/ubuntu/UFL.txt), вместе с attribution из проверенной SFNT name table. Без manifest или при несовпадении хешей gap остаётся missing. |
| OpenVR headers и Windows `openvr_api` | [server_openvr build script](https://github.com/alvr-org/ALVR/blob/a9f6542fa507a841f40ab4f3fcb531427cd02550/alvr/server_openvr/build.rs#L65) использует submodule headers; строки 188–195 линкуют Windows library. Submodule pin: `4c85abcb7f7f1f02adaf3812018c99fc593bc341`; [OpenVR LICENSE](https://github.com/ValveSoftware/openvr/blob/4c85abcb7f7f1f02adaf3812018c99fc593bc341/LICENSE) — BSD-3-Clause, Copyright (c) 2015 Valve Corporation. | Это отдельные non-Cargo build/linked inputs Windows server. Collector их не обходит и не собирает автоматически; `openvr/LICENSE` и provenance требуется сохранить отдельно для соответствующей поставки. Наличие этих материалов в Android client APK не установлено. |

Подготовленные неизменённые notices и provenance находятся в [third_party/alvr-build-inputs](../third_party/alvr-build-inputs). Полный UFL текст сохранён как HTTP response bytes; attribution содержит исходные символы SFNT-полей в UTF-8, а provenance — хеши исходных записей. OpenVR LICENSE скопирован из проверенного submodule без изменения CRLF. Официальный pinned remote имеет LF; равенство текста после только CRLF→LF проверено и оба SHA записаны. Для OpenVR source assets явно записаны проверенные exact-hash варианты canonical LF и Windows checkout CRLF; collector сам не нормализует входные файлы.

`external_notice_requirements` в JSON и отдельный раздел Markdown сохраняют статус и ограничения. `--external-notice-manifest` проверяет repository/revision, обязательные notices, их SHA и реальные source asset SHA, затем копирует notices в отдельный output и отмечает requirement resolved. Без доказательств font gap остаётся в `missing_license_texts` с exit code 2. Наличие всего Cargo graph или resolved notices не означает, что каждый перечисленный package/материал включён в APK, и не устанавливает полную provenance связанной OpenVR binary distribution. Автоматическое скачивание внешних материалов collector не выполняет.

Проверка collector: `python -m unittest discover -s scripts -p test_collect_licenses.py -v`. Fixtures проверяют потерю provenance и ошибочное наследование, не запускают внешние процессы и не используют сеть.

## Ошибки опубликованного repository и сетевые сбои

HTTP404, недоступный upstream или некорректный JSON при сборе notice не прерывают обработку остальных packages: collector сохраняет inventory и записывает package/version/repository/revision в `missing_license_texts`, возвращая exit code 2. Частично загруженные notices остаются видны в текущем отчёте, но не сохраняются как полный успешный upstream cache.

Для `wit-bindgen-rt 0.33.0` опубликованное поле repository указывает на `bytecodealliance/wasi-rs`, тогда как `.cargo_vcs_info` задаёт commit `66bfda38bee488df27692311e364d79a3cd301a7` и `crates/guest-rust/rt`. Проверен [пакет на этом commit в wit-bindgen](https://github.com/bytecodealliance/wit-bindgen/blob/66bfda38bee488df27692311e364d79a3cd301a7/crates/guest-rust/rt/Cargo.toml): manifest byte-identical опубликованному `Cargo.toml.orig`. [Workspace manifest на том же commit](https://github.com/bytecodealliance/wit-bindgen/blob/66bfda38bee488df27692311e364d79a3cd301a7/Cargo.toml) подтверждает version и license, а также само ошибочное repository-поле. Узкое resolution применяется только при совпадении name/version/revision, VCS path и точных SHA обоих проверенных manifests. Declared repository сохраняется; actual notice URLs и отдельный `upstream_source_resolution` указывают проверенный wit-bindgen источник. Proof manifests сохраняются без изменений, с URL и SHA. Другие неподтверждённые URL автоматически не подменяются.
