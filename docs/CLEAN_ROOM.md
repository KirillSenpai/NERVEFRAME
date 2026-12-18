# Clean-room development process

This is the project's engineering process for independently implementing observed Virtual Desktop behavior. It is not a legal clearance opinion or a guarantee against claims. Applicable law, licenses, contracts, trademarks and other rights need separate consideration for a public release.

## Separation of research and implementation

1. A researcher studies public product documentation and authorized, observable behavior of a specific reference version. Binary research, if later needed, belongs to the research side.
2. Raw research remains outside the repository, under the ignored local research area in the configured work cache. It is not provided to implementation agents.
3. The researcher writes a sanitized specification: inputs, outputs, user-visible transitions, interoperability requirements, measurements, uncertainties and reproducible acceptance criteria. It contains original explanatory text and source references.
4. Implementation agents receive only that specification, public platform/API documentation and appropriately licensed open-source components. Each feature should identify the reference-behavior requirement it satisfies.
5. Testers compare observable results under matching conditions and report differences. They distinguish confirmed behavior, inferred behavior and untested assumptions.

For agent work, use a fresh context for the research role. Do not later reuse a context containing raw proprietary implementation details as an implementation context. The coordinator passes the sanitized specification, not raw decompiler exports, original code, memory dumps, assets or internal implementation transcripts.

## Specification format

Each reference requirement records:

- A stable feature ID and the reference product/version.
- An observation or public primary source with the research date.
- The observable behavior in our own words.
- Confidence: documented, directly observed, inferred, or needs observation.
- An acceptance test and any measurements required.

Start with [the public-source feature matrix](reference-behavior/virtual-desktop-features.md). Current product documentation and the supplied 1.24 installer must not be assumed to describe the same version.

## Provenance of the current implementation

The initial reference-file inspection covered installer signatures, version information, PE/container metadata and APK file names. No recovered Virtual Desktop method bodies, source code, shaders, visual assets or private protocol implementation were used in the native smoke application or JPEG desktop preview.

The current code was written for this project using public Rust/OpenXR/GLES, Android and Win32 interfaces plus the dependencies recorded in Cargo.lock and THIRD_PARTY.md. This records the process followed so far; it does not retroactively certify every possible legal interpretation of a clean-room implementation.

Keep these distinctions explicit:

- Matching a documented user-visible feature is a functional requirement.
- Reusing source from ALVR or another open-source project is a licensed dependency decision, with preserved notices and compatible distribution terms.
- Original branding, UI text, artwork, proprietary source and decompiler output do not become open-source project material merely because they were inspected.
- A prototype quality target is an engineering proposal, not evidence of the reference product's internal technique.

## Evidence and publication

Record source URLs, artifact versions/hashes, independent implementation decisions and test results. Keep secrets, private device addresses, signing keys and raw research out of exported source archives. Do not claim measured superiority until a controlled comparison supports it.

Primary background sources include the [U.S. Copyright Office's computer-program guidance](https://www.copyright.gov/register/tx-programs.html), which distinguishes copyrightable expression from ideas and program logic in the U.S. context. It does not establish the law applicable to this project or grant permission for a particular reverse-engineering activity.
