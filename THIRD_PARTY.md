# Third-party notices

For the Desktop/AR alpha use the package-specific inventories. The Quest APK contains `assets/licenses/THIRD_PARTY.md` and `assets/licenses/third_party/dependencies.json`. The Windows ZIP contains its own `THIRD_PARTY.md` and `third_party/dependencies.json`. FFmpeg is retrieved separately by the user. See [Host kit](docs/HOST_KIT.md) and [PCVR notices](docs/PCVR_LICENSE_COLLECTION.md). The historical inventory below describes the earlier prototype only.

This inventory contains **91 Cargo dependency packages** and the separately packaged **OpenXR Android loader 1.1.65**.

Cargo scope is the complete supplied metadata graph, including build dependencies, proc macros, and target-specific packages. A listed package is not necessarily linked into the Android APK. Android system libraries, Rust/Android/JDK build toolchains, and their distributions are outside this application dependency inventory.

License expressions below reproduce package declarations. Text files are preserved byte-for-byte from published crate archives, exact upstream Git revisions when an archive omitted root licenses, or the loader AAR. Source URLs and SHA-256 checksums are recorded in [third_party/dependencies.json](third_party/dependencies.json). Copyright/NOTICE/AUTHORS files found alongside license texts are also retained. Alternative license expressions are reproduced without choosing a license on the user's behalf.

Declared license expressions containing a GPL-family identifier: r-efi 6.0.0. An OR expression may also offer MIT or Apache-2.0 alternatives; this flag does not select a license or establish that a package is linked into either application.

This records source metadata and bundled notices; it is not a legal opinion or a binary provenance audit.

This software is based in part on the work of the Independent JPEG Group. The jpeg-encoder IJG terms and copyright notices are preserved verbatim in its embedded source-header notice; its `(MIT OR Apache-2.0) AND IJG` expression includes an additional IJG requirement.

| Package | Version | Declared license | Repository / notices |
| --- | --- | --- | --- |
| android-activity | 0.6.1 | MIT OR Apache-2.0 | [repository](https://github.com/rust-mobile/android-activity), [notices](third_party/cargo/android-activity-0.6.1) |
| android-properties | 0.2.2 | MIT | [repository](https://github.com/miklelappo/android-properties), [notices](third_party/cargo/android-properties-0.2.2) |
| anyhow | 1.0.104 | MIT OR Apache-2.0 | [repository](https://github.com/dtolnay/anyhow), [notices](third_party/cargo/anyhow-1.0.104) |
| bitflags | 2.13.2 | MIT OR Apache-2.0 | [repository](https://github.com/bitflags/bitflags), [notices](third_party/cargo/bitflags-2.13.2) |
| bumpalo | 3.20.3 | MIT OR Apache-2.0 | [repository](https://github.com/fitzgen/bumpalo), [notices](third_party/cargo/bumpalo-3.20.3) |
| bytes | 1.12.1 | MIT | [repository](https://github.com/tokio-rs/bytes), [notices](third_party/cargo/bytes-1.12.1) |
| cc | 1.11.1 | MIT OR Apache-2.0 | [repository](https://github.com/rust-lang/cc-rs), [notices](third_party/cargo/cc-1.11.1) |
| cesu8 | 1.1.0 | Apache-2.0/MIT | [repository](https://github.com/emk/cesu8-rs), [notices](third_party/cargo/cesu8-1.1.0) |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 | [repository](https://github.com/rust-lang/cfg-if), [notices](third_party/cargo/cfg-if-1.0.5) |
| combine | 4.6.9 | MIT | [repository](https://github.com/Marwes/combine), [notices](third_party/cargo/combine-4.6.9) |
| equivalent | 1.0.3 | Apache-2.0 OR MIT | [repository](https://github.com/indexmap-rs/equivalent), [notices](third_party/cargo/equivalent-1.0.3) |
| find-msvc-tools | 0.1.15 | MIT OR Apache-2.0 | [repository](https://github.com/rust-lang/cc-rs), [notices](third_party/cargo/find-msvc-tools-0.1.15) |
| futures-core | 0.3.34 | MIT OR Apache-2.0 | [repository](https://github.com/rust-lang/futures-rs), [notices](third_party/cargo/futures-core-0.3.34) |
| futures-task | 0.3.34 | MIT OR Apache-2.0 | [repository](https://github.com/rust-lang/futures-rs), [notices](third_party/cargo/futures-task-0.3.34) |
| futures-util | 0.3.34 | MIT OR Apache-2.0 | [repository](https://github.com/rust-lang/futures-rs), [notices](third_party/cargo/futures-util-0.3.34) |
| getrandom | 0.4.3 | MIT OR Apache-2.0 | [repository](https://github.com/rust-random/getrandom), [notices](third_party/cargo/getrandom-0.4.3) |
| glam | 0.34.2 | MIT OR Apache-2.0 | [repository](https://github.com/bitshifter/glam-rs), [notices](third_party/cargo/glam-0.34.2) |
| glow | 0.18.0 | MIT OR Apache-2.0 OR Zlib | [repository](https://github.com/grovesNL/glow), [notices](third_party/cargo/glow-0.18.0) |
| hashbrown | 0.17.1 | MIT OR Apache-2.0 | [repository](https://github.com/rust-lang/hashbrown), [notices](third_party/cargo/hashbrown-0.17.1) |
| indexmap | 2.14.2 | Apache-2.0 OR MIT | [repository](https://github.com/indexmap-rs/indexmap), [notices](third_party/cargo/indexmap-2.14.2) |
| itoa | 1.0.18 | MIT OR Apache-2.0 | [repository](https://github.com/dtolnay/itoa), [notices](third_party/cargo/itoa-1.0.18) |
| jni | 0.21.1 | MIT/Apache-2.0 | [repository](https://github.com/jni-rs/jni-rs), [notices](third_party/cargo/jni-0.21.1) |
| jni | 0.22.4 | MIT OR Apache-2.0 | [repository](https://github.com/jni-rs/jni-rs), [notices](third_party/cargo/jni-0.22.4) |
| jni-macros | 0.22.4 | MIT OR Apache-2.0 | [repository](https://github.com/jni-rs/jni-rs), [notices](third_party/cargo/jni-macros-0.22.4) |
| jni-sys | 0.3.1 | MIT OR Apache-2.0 | [repository](https://github.com/jni-rs/jni-sys), [notices](third_party/cargo/jni-sys-0.3.1) |
| jni-sys | 0.4.1 | MIT OR Apache-2.0 | [repository](https://github.com/jni-rs/jni-sys), [notices](third_party/cargo/jni-sys-0.4.1) |
| jni-sys-macros | 0.4.1 | MIT OR Apache-2.0 | [repository](https://github.com/jni-rs/jni-sys), [notices](third_party/cargo/jni-sys-macros-0.4.1) |
| jobserver | 0.1.35 | MIT OR Apache-2.0 | [repository](https://github.com/rust-lang/jobserver-rs), [notices](third_party/cargo/jobserver-0.1.35) |
| jpeg-decoder | 0.3.2 | MIT OR Apache-2.0 | [repository](https://github.com/image-rs/jpeg-decoder), [notices](third_party/cargo/jpeg-decoder-0.3.2) |
| jpeg-encoder | 0.6.1 | (MIT OR Apache-2.0) AND IJG | [repository](https://github.com/vstroebel/jpeg-encoder), [notices](third_party/cargo/jpeg-encoder-0.6.1) |
| js-sys | 0.3.107 | MIT OR Apache-2.0 | [repository](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/js-sys), [notices](third_party/cargo/js-sys-0.3.107) |
| libc | 0.2.191 | MIT OR Apache-2.0 | [repository](https://github.com/rust-lang/libc), [notices](third_party/cargo/libc-0.2.191) |
| libloading | 0.9.0 | ISC | [repository](https://github.com/nagisa/rust_libloading/), [notices](third_party/cargo/libloading-0.9.0) |
| log | 0.4.35 | MIT OR Apache-2.0 | [repository](https://github.com/rust-lang/log), [notices](third_party/cargo/log-0.4.35) |
| memchr | 2.8.3 | Unlicense OR MIT | [repository](https://github.com/BurntSushi/memchr), [notices](third_party/cargo/memchr-2.8.3) |
| ndk | 0.9.0 | MIT OR Apache-2.0 | [repository](https://github.com/rust-mobile/ndk), [notices](third_party/cargo/ndk-0.9.0) |
| ndk-context | 0.1.1 | MIT OR Apache-2.0 | [repository](https://github.com/rust-windowing/android-ndk-rs), [notices](third_party/cargo/ndk-context-0.1.1) |
| ndk-sys | 0.6.0+11769913 | MIT OR Apache-2.0 | [repository](https://github.com/rust-mobile/ndk), [notices](third_party/cargo/ndk-sys-0.6.0+11769913) |
| num_enum | 0.7.6 | BSD-3-Clause OR MIT OR Apache-2.0 | [repository](https://github.com/illicitonion/num_enum), [notices](third_party/cargo/num_enum-0.7.6) |
| num_enum_derive | 0.7.6 | BSD-3-Clause OR MIT OR Apache-2.0 | [repository](https://github.com/illicitonion/num_enum), [notices](third_party/cargo/num_enum_derive-0.7.6) |
| openxr | 0.22.0 | MIT OR Apache-2.0 | [repository](https://github.com/Ralith/openxrs), [notices](third_party/cargo/openxr-0.22.0) |
| openxr-sys | 0.14.0 | MIT OR Apache-2.0 | [repository](https://github.com/Ralith/openxrs), [notices](third_party/cargo/openxr-sys-0.14.0) |
| pin-project-lite | 0.2.17 | Apache-2.0 OR MIT | [repository](https://github.com/taiki-e/pin-project-lite), [notices](third_party/cargo/pin-project-lite-0.2.17) |
| proc-macro-crate | 3.5.0 | MIT OR Apache-2.0 | [repository](https://github.com/bkchr/proc-macro-crate), [notices](third_party/cargo/proc-macro-crate-3.5.0) |
| proc-macro2 | 1.0.107 | MIT OR Apache-2.0 | [repository](https://github.com/dtolnay/proc-macro2), [notices](third_party/cargo/proc-macro2-1.0.107) |
| quote | 1.0.47 | MIT OR Apache-2.0 | [repository](https://github.com/dtolnay/quote), [notices](third_party/cargo/quote-1.0.47) |
| r-efi | 6.0.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later | [repository](https://github.com/r-efi/r-efi), [notices](third_party/cargo/r-efi-6.0.0) |
| rustc_version | 0.4.1 | MIT OR Apache-2.0 | [repository](https://github.com/djc/rustc-version-rs), [notices](third_party/cargo/rustc_version-0.4.1) |
| rustversion | 1.0.23 | MIT OR Apache-2.0 | [repository](https://github.com/dtolnay/rustversion), [notices](third_party/cargo/rustversion-1.0.23) |
| same-file | 1.0.6 | Unlicense/MIT | [repository](https://github.com/BurntSushi/same-file), [notices](third_party/cargo/same-file-1.0.6) |
| semver | 1.0.28 | MIT OR Apache-2.0 | [repository](https://github.com/dtolnay/semver), [notices](third_party/cargo/semver-1.0.28) |
| serde | 1.0.229 | MIT OR Apache-2.0 | [repository](https://github.com/serde-rs/serde), [notices](third_party/cargo/serde-1.0.229) |
| serde_core | 1.0.229 | MIT OR Apache-2.0 | [repository](https://github.com/serde-rs/serde), [notices](third_party/cargo/serde_core-1.0.229) |
| serde_derive | 1.0.229 | MIT OR Apache-2.0 | [repository](https://github.com/serde-rs/serde), [notices](third_party/cargo/serde_derive-1.0.229) |
| serde_json | 1.0.154 | MIT OR Apache-2.0 | [repository](https://github.com/serde-rs/json), [notices](third_party/cargo/serde_json-1.0.154) |
| shlex | 2.0.1 | MIT OR Apache-2.0 | [repository](https://github.com/comex/rust-shlex), [notices](third_party/cargo/shlex-2.0.1) |
| simd_cesu8 | 1.2.0 | Apache-2.0 OR MIT | [repository](https://github.com/seancroach/simd_cesu8), [notices](third_party/cargo/simd_cesu8-1.2.0) |
| simdutf8 | 0.1.5 | MIT OR Apache-2.0 | [repository](https://github.com/rusticstuff/simdutf8), [notices](third_party/cargo/simdutf8-0.1.5) |
| slab | 0.4.12 | MIT | [repository](https://github.com/tokio-rs/slab), [notices](third_party/cargo/slab-0.4.12) |
| slotmap | 1.1.1 | Zlib | [repository](https://github.com/orlp/slotmap), [notices](third_party/cargo/slotmap-1.1.1) |
| syn | 2.0.119 | MIT OR Apache-2.0 | [repository](https://github.com/dtolnay/syn), [notices](third_party/cargo/syn-2.0.119) |
| syn | 3.0.9 | MIT OR Apache-2.0 | [repository](https://github.com/dtolnay/syn), [notices](third_party/cargo/syn-3.0.9) |
| thiserror | 1.0.69 | MIT OR Apache-2.0 | [repository](https://github.com/dtolnay/thiserror), [notices](third_party/cargo/thiserror-1.0.69) |
| thiserror | 2.0.21 | MIT OR Apache-2.0 | [repository](https://github.com/dtolnay/thiserror), [notices](third_party/cargo/thiserror-2.0.21) |
| thiserror-impl | 1.0.69 | MIT OR Apache-2.0 | [repository](https://github.com/dtolnay/thiserror), [notices](third_party/cargo/thiserror-impl-1.0.69) |
| thiserror-impl | 2.0.21 | MIT OR Apache-2.0 | [repository](https://github.com/dtolnay/thiserror), [notices](third_party/cargo/thiserror-impl-2.0.21) |
| toml_datetime | 1.1.3+spec-1.1.0 | MIT OR Apache-2.0 | [repository](https://github.com/toml-rs/toml), [notices](third_party/cargo/toml_datetime-1.1.3+spec-1.1.0) |
| toml_edit | 0.25.19+spec-1.1.0 | MIT OR Apache-2.0 | [repository](https://github.com/toml-rs/toml), [notices](third_party/cargo/toml_edit-0.25.19+spec-1.1.0) |
| toml_parser | 1.1.5+spec-1.1.0 | MIT OR Apache-2.0 | [repository](https://github.com/toml-rs/toml), [notices](third_party/cargo/toml_parser-1.1.5+spec-1.1.0) |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 | [repository](https://github.com/dtolnay/unicode-ident), [notices](third_party/cargo/unicode-ident-1.0.27) |
| version_check | 0.9.5 | MIT/Apache-2.0 | [repository](https://github.com/SergioBenitez/version_check), [notices](third_party/cargo/version_check-0.9.5) |
| walkdir | 2.5.0 | Unlicense/MIT | [repository](https://github.com/BurntSushi/walkdir), [notices](third_party/cargo/walkdir-2.5.0) |
| wasm-bindgen | 0.2.130 | MIT OR Apache-2.0 | [repository](https://github.com/wasm-bindgen/wasm-bindgen), [notices](third_party/cargo/wasm-bindgen-0.2.130) |
| wasm-bindgen-macro | 0.2.130 | MIT OR Apache-2.0 | [repository](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/macro), [notices](third_party/cargo/wasm-bindgen-macro-0.2.130) |
| wasm-bindgen-macro-support | 0.2.130 | MIT OR Apache-2.0 | [repository](https://github.com/wasm-bindgen/wasm-bindgen/tree/main/crates/macro-support), [notices](third_party/cargo/wasm-bindgen-macro-support-0.2.130) |
| wasm-bindgen-shared | 0.2.130 | MIT OR Apache-2.0 | [repository](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/shared), [notices](third_party/cargo/wasm-bindgen-shared-0.2.130) |
| web-sys | 0.3.107 | MIT OR Apache-2.0 | [repository](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/web-sys), [notices](third_party/cargo/web-sys-0.3.107) |
| winapi-util | 0.1.11 | Unlicense OR MIT | [repository](https://github.com/BurntSushi/winapi-util), [notices](third_party/cargo/winapi-util-0.1.11) |
| windows-link | 0.2.1 | MIT OR Apache-2.0 | [repository](https://github.com/microsoft/windows-rs), [notices](third_party/cargo/windows-link-0.2.1) |
| windows-sys | 0.45.0 | MIT OR Apache-2.0 | [repository](https://github.com/microsoft/windows-rs), [notices](third_party/cargo/windows-sys-0.45.0) |
| windows-sys | 0.61.2 | MIT OR Apache-2.0 | [repository](https://github.com/microsoft/windows-rs), [notices](third_party/cargo/windows-sys-0.61.2) |
| windows-targets | 0.42.2 | MIT OR Apache-2.0 | [repository](https://github.com/microsoft/windows-rs), [notices](third_party/cargo/windows-targets-0.42.2) |
| windows_aarch64_gnullvm | 0.42.2 | MIT OR Apache-2.0 | [repository](https://github.com/microsoft/windows-rs), [notices](third_party/cargo/windows_aarch64_gnullvm-0.42.2) |
| windows_aarch64_msvc | 0.42.2 | MIT OR Apache-2.0 | [repository](https://github.com/microsoft/windows-rs), [notices](third_party/cargo/windows_aarch64_msvc-0.42.2) |
| windows_i686_gnu | 0.42.2 | MIT OR Apache-2.0 | [repository](https://github.com/microsoft/windows-rs), [notices](third_party/cargo/windows_i686_gnu-0.42.2) |
| windows_i686_msvc | 0.42.2 | MIT OR Apache-2.0 | [repository](https://github.com/microsoft/windows-rs), [notices](third_party/cargo/windows_i686_msvc-0.42.2) |
| windows_x86_64_gnu | 0.42.2 | MIT OR Apache-2.0 | [repository](https://github.com/microsoft/windows-rs), [notices](third_party/cargo/windows_x86_64_gnu-0.42.2) |
| windows_x86_64_gnullvm | 0.42.2 | MIT OR Apache-2.0 | [repository](https://github.com/microsoft/windows-rs), [notices](third_party/cargo/windows_x86_64_gnullvm-0.42.2) |
| windows_x86_64_msvc | 0.42.2 | MIT OR Apache-2.0 | [repository](https://github.com/microsoft/windows-rs), [notices](third_party/cargo/windows_x86_64_msvc-0.42.2) |
| winnow | 1.0.5 | MIT | [repository](https://github.com/winnow-rs/winnow), [notices](third_party/cargo/winnow-1.0.5) |
| zmij | 1.0.23 | MIT | [repository](https://github.com/dtolnay/zmij), [notices](third_party/cargo/zmij-1.0.23) |
| openxr_loader_for_android | 1.1.65 | Apache-2.0 | [repository](https://github.com/KhronosGroup/OpenXR-SDK-Source), [notices](third_party/openxr-loader-1.1.65) |

## External FFmpeg media toolchain

The desktop host invokes a separate FFmpeg process from a pinned LGPL shared build. FFmpeg and its DLLs are outside the Cargo dependency graph above; its binaries are downloaded into the local development cache and are not included in this source repository or the Android APK.

The verified build reports `LGPL-3.0-or-later`. Its exact source revision, build recipes, archive and binary hashes, and reported license are recorded in [third_party/ffmpeg/provenance.json](third_party/ffmpeg/provenance.json). Preserved upstream license texts are in [third_party/ffmpeg](third_party/ffmpeg). See [docs/MEDIA_TOOLCHAIN.md](docs/MEDIA_TOOLCHAIN.md) for the build configuration, source and notice requirements when redistributing the external media toolchain.

Regenerate the Cargo and OpenXR inventory with Python 3.9+:

```text
python scripts/collect_licenses.py --metadata <cargo-metadata.json> --loader-aar <loader.aar> --loader-version 1.1.65 --fetch-missing
```

The metadata file may contain local source paths because the collector needs to read the Cargo cache; generated inventory and notices do not include those paths. Omit `--fetch-missing` to reuse already collected, hash-checked upstream notices without network access.
