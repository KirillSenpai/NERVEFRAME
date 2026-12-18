[CmdletBinding()]
param(
    [string]$ToolchainConfig,
    [ValidateRange(1,16)][int]$Jobs = 2,
    [switch]$Offline,
    [switch]$SkipPackage,
    [switch]$FetchMissingNotices,
    [switch]$LocalTest
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$project = Split-Path -Parent $PSScriptRoot
if (-not $ToolchainConfig) { $ToolchainConfig = Join-Path $project '.local/toolchain.json' }
$tc = Get-Content -LiteralPath $ToolchainConfig -Raw | ConvertFrom-Json
if (-not $tc.workRoot -or -not $tc.cargoHome -or -not $tc.rustupHome) {
    throw 'Configure workRoot, cargoHome and rustupHome in the local toolchain file.'
}
if ($Offline -and $FetchMissingNotices) { throw '-Offline and -FetchMissingNotices are mutually exclusive.' }
$target = 'aarch64-linux-android'
$crate = Join-Path $project 'crates/quest-pcvr'
$manifest = Join-Path $crate 'Cargo.toml'
$build = Join-Path $tc.workRoot 'build/quest-pcvr'
$cargoTarget = Join-Path $tc.workRoot 'build/alvr-client-core/target'
$artifact = Join-Path $project 'artifacts/pcvr/quest-preview'
$inventory = Join-Path $artifact 'notice-inventory'
$ndk = Join-Path $tc.androidNdkHome 'toolchains/llvm/prebuilt/windows-x86_64/bin'
$vsCmake = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/2019/BuildTools/Common7/IDE/CommonExtensions/Microsoft/CMake'
$cmake = Join-Path $vsCmake 'CMake/bin/cmake.exe'
$ninja = Join-Path $vsCmake 'Ninja/ninja.exe'
if (-not (Test-Path -LiteralPath $cmake)) { $cmake = $tc.cmakeExe }
if (-not $cmake -or -not (Test-Path -LiteralPath $cmake)) {
    throw 'CMake is required for the Oboe Android audio build.'
}

function Invoke-Checked([string]$exe, [string[]]$argsList) {
    & $exe @argsList
    if ($LASTEXITCODE -ne 0) { throw "$exe failed with exit code $LASTEXITCODE." }
}
function File-Sha256([string]$path) {
    (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
}

$buildEnv = @{
    JAVA_HOME = $tc.javaHome
    CARGO_HOME = $tc.cargoHome
    RUSTUP_HOME = $tc.rustupHome
    CARGO_TARGET_DIR = $cargoTarget
    CARGO_BUILD_JOBS = [string]$Jobs
    ANDROID_HOME = $tc.androidSdkRoot
    ANDROID_SDK_ROOT = $tc.androidSdkRoot
    ANDROID_NDK_HOME = $tc.androidNdkHome
    ANDROID_NDK_ROOT = $tc.androidNdkHome
    CMAKE = $cmake
    CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $tc.androidClangExe
    CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS = '-C link-arg=--target=aarch64-linux-android29 -C link-arg=-Wl,-z,max-page-size=16384'
    CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = $tc.hostRustLinker
    CC_aarch64_linux_android = Join-Path $ndk 'aarch64-linux-android29-clang.cmd'
    CXX_aarch64_linux_android = Join-Path $ndk 'aarch64-linux-android29-clang++.cmd'
    AR_aarch64_linux_android = Join-Path $ndk 'llvm-ar.exe'
    PATH = @((Split-Path -Parent $cmake), (Split-Path -Parent $ninja), $tc.hostToolBin,
        (Split-Path -Parent $tc.cargoExe), $ndk, (Join-Path $tc.javaHome 'bin'), $env:PATH) -join ';'
}
if (Test-Path -LiteralPath $ninja) {
    $buildEnv.CMAKE_GENERATOR = 'Ninja'
    $buildEnv.CMAKE_MAKE_PROGRAM = $ninja
}
$previousEnv = @{}

try {
    foreach ($name in $buildEnv.Keys) {
        $previousEnv[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
        [Environment]::SetEnvironmentVariable($name, $buildEnv[$name], 'Process')
    }
    $cargoFlags = @('--locked', '--manifest-path', $manifest)
    if ($Offline) { $cargoFlags += '--offline' }
    Invoke-Checked $tc.cargoExe (@('build', '--release', '--target', $target) + $cargoFlags)
    if ($SkipPackage) { return }

    foreach ($directory in @($build, $artifact, $inventory)) {
        New-Item -ItemType Directory -Path $directory -Force | Out-Null
    }
    $appLibrary = Join-Path $cargoTarget "$target/release/libopenstreamxr_pcvr.so"
    $loaderRoot = Join-Path $tc.workRoot 'deps/openxr-loader'
    $loader = Join-Path $loaderRoot 'libopenxr_loader.so'
    $loaderAar = Join-Path $loaderRoot 'openxr_loader_for_android-1.1.65.aar'
    if (-not ((Test-Path -LiteralPath $loader) -and (Test-Path -LiteralPath $loaderAar) -and
        (Test-Path -LiteralPath (Join-Path $loaderRoot 'provenance.json')))) {
        if ($Offline) { throw 'The pinned OpenXR loader is missing from the local cache.' }
        Invoke-Checked $tc.pythonExe @((Join-Path $PSScriptRoot 'fetch_openxr_loader.py'), '--destination', $loaderRoot)
    }
    $loaderProvenance = Get-Content -LiteralPath (Join-Path $loaderRoot 'provenance.json') -Raw | ConvertFrom-Json
    if ($loaderProvenance.version -ne '1.1.65' -or $loaderProvenance.sha256 -ne (File-Sha256 $loaderAar) -or
        $loaderProvenance.arm64LibrarySha256 -ne (File-Sha256 $loader)) {
        throw 'OpenXR loader or AAR hash does not match the cached provenance.'
    }

    $readelf = Join-Path $ndk 'llvm-readelf.exe'
    $nativeReport = foreach ($library in @($appLibrary, $loader)) {
        $elf = @(Invoke-Checked $readelf @('-h', '-l', '-d', '--dyn-syms', '--wide', $library))
        $elfText = $elf -join "`n"
        if ($elfText -notmatch '(?m)^\s*Class:\s+ELF64\s*$' -or
            $elfText -notmatch '(?m)^\s*Machine:\s+AArch64\s*$' -or
            $elfText -notmatch '(?m)^\s*Type:\s+DYN\s') {
            throw "Expected an AArch64 shared library: $library"
        }
        $segments = @($elf | Where-Object { $_ -match '^\s*LOAD\s+' })
        if (-not $segments -or @($segments | Where-Object {
            $align = ($_ -split '\s+')[-1]
            $align -notmatch '^0x[0-9a-f]+$' -or [Convert]::ToUInt64($align.Substring(2), 16) -lt 16384
        }).Count) { throw "ELF LOAD segment lacks 16 KiB alignment: $library" }
        $needed = @([regex]::Matches($elfText, '\(NEEDED\).*?\[([^\]]+)\]') | ForEach-Object { $_.Groups[1].Value })
        $androidLibraries = @('libandroid.so', 'libaaudio.so', 'libc.so', 'libdl.so', 'libEGL.so',
            'libGLESv2.so', 'libGLESv3.so', 'liblog.so', 'libm.so', 'libmediandk.so',
            'libOpenSLES.so', 'libopenxr_loader.so')
        $unpackaged = @($needed | Where-Object { $_ -cnotin $androidLibraries })
        if ($unpackaged.Count) { throw "Unpackaged native dependency of $library ($($unpackaged -join ', '))." }
        if ($library -eq $appLibrary -and
            $elfText -notmatch '(?m)\bGLOBAL\s+DEFAULT\s+\d+\s+ANativeActivity_onCreate\s*$') {
            throw 'NativeActivity entry point is missing from the dynamic symbol table.'
        }
        [ordered]@{ name = [IO.Path]::GetFileName($library); sha256 = (File-Sha256 $library); needed = $needed }
    }

    $metadata = Join-Path $build 'cargo-metadata-android.json'
    Invoke-Checked $tc.cargoExe (@('metadata', '--format-version', '1', '--filter-platform', $target) + $cargoFlags) |
        Set-Content -LiteralPath $metadata -Encoding utf8NoBOM
    $collectArgs = @((Join-Path $PSScriptRoot 'collect_licenses.py'), '--metadata', $metadata,
        '--loader-aar', $loaderAar, '--project-root', $inventory, '--scope', 'android-arm64',
        '--external-notice-manifest', (Join-Path $project 'third_party/alvr-build-inputs/provenance.json'),
        '--oboe-notice-manifest', (Join-Path $project 'third_party/oboe-vendor/provenance.json'))
    if ($FetchMissingNotices) { $collectArgs += '--fetch-missing' }
    & $tc.pythonExe @collectArgs
    $noticeExit = $LASTEXITCODE
    $noticePath = Join-Path $inventory 'third_party/dependencies.json'
    if ($noticeExit -notin @(0, 2) -or -not (Test-Path -LiteralPath $noticePath)) { throw 'Notice collection failed.' }
    $notices = Get-Content -LiteralPath $noticePath -Raw | ConvertFrom-Json
    if ($notices.cargo_metadata_sha256 -ne (File-Sha256 $metadata)) { throw 'Notice inventory is stale.' }
    if ($noticeExit -ne 0 -and -not $LocalTest) {
        throw 'Notice inventory has gaps. See artifacts/pcvr/quest-preview/notice-inventory/THIRD_PARTY.md. For local device tests only, pass -LocalTest.'
    }

    $aapt2 = Join-Path $tc.buildToolsDir 'aapt2.exe'
    $zipalign = Join-Path $tc.buildToolsDir 'zipalign.exe'
    $signer = Join-Path $tc.buildToolsDir 'apksigner.bat'
    $base = Join-Path $build 'base.apk'
    $unaligned = Join-Path $build 'unaligned.apk'
    $aligned = Join-Path $build 'aligned.apk'
    $signed = Join-Path $build 'signed.apk'
    Invoke-Checked $aapt2 @('link', '-o', $base, '--manifest', (Join-Path $crate 'AndroidManifest.xml'),
        '-I', $tc.androidPlatformJar, '--min-sdk-version', '29', '--target-sdk-version', '34')
    Invoke-Checked $tc.pythonExe @((Join-Path $PSScriptRoot 'package_apk.py'), '--base', $base,
        '--app-library', $appLibrary, '--app-library-name', 'libopenstreamxr_pcvr.so',
        '--loader-library', $loader, '--notices-root', $inventory, '--output', $unaligned)
    Invoke-Checked $zipalign @('-P', '16', '-f', '4', $unaligned, $aligned)

    $keyRoot = Join-Path $tc.workRoot 'keys'
    $keystore = Join-Path $keyRoot 'openstreamxr-development.p12'
    if (-not (Test-Path -LiteralPath $keystore)) {
        New-Item -ItemType Directory -Path $keyRoot -Force | Out-Null
        Invoke-Checked (Join-Path $tc.javaHome 'bin/keytool.exe') @('-genkeypair', '-keystore', $keystore,
            '-storetype', 'PKCS12', '-storepass', 'android', '-keypass', 'android', '-alias', 'androiddebugkey',
            '-keyalg', 'RSA', '-keysize', '2048', '-validity', '10000', '-dname', 'CN=OpenStreamXR Development', '-noprompt')
    }
    Invoke-Checked $signer @('sign', '--ks', $keystore, '--ks-pass', 'pass:android',
        '--ks-key-alias', 'androiddebugkey', '--out', $signed, $aligned)
    Invoke-Checked $signer @('verify', '--verbose', '--print-certs', $signed)
    Invoke-Checked $zipalign @('-c', '-P', '16', '4', $signed)
    $badging = (Invoke-Checked $aapt2 @('dump', 'badging', $signed)) -join "`n"
    if ($badging -notmatch "(?m)^package: name='org\.openstreamxr\.pcvr' versionCode='\d+' versionName='([0-9A-Za-z.+_-]+)'" -or
        $badging -notmatch "(?m)^native-code: 'arm64-v8a'\s*$") { throw 'Unexpected APK package or ABI.' }
    $null = $badging -match "versionName='([0-9A-Za-z.+_-]+)'"
    $version = $Matches[1]
    $apk = Join-Path $artifact "openstreamxr-pcvr-$version-arm64-debug.apk"
    Copy-Item -LiteralPath $signed -Destination $apk -Force
    $hash = File-Sha256 $apk
    "$hash  $([IO.Path]::GetFileName($apk))" | Set-Content -LiteralPath "$apk.sha256" -Encoding ascii
    $inputs = @('crates/quest-pcvr/Cargo.toml', 'crates/quest-pcvr/Cargo.lock',
        'crates/quest-pcvr/AndroidManifest.xml', 'crates/pcvr-client/Cargo.toml', 'src/pcvr_video.rs')
    foreach ($sourceDir in @('crates/quest-pcvr/src', 'crates/pcvr-client/src')) {
        $inputs += Get-ChildItem -LiteralPath (Join-Path $project $sourceDir) -Recurse -File -Filter '*.rs' |
            ForEach-Object { [IO.Path]::GetRelativePath($project, $_.FullName).Replace('\', '/') }
    }
    [ordered]@{
        builtAtUtc = [DateTime]::UtcNow.ToString('o')
        package = 'org.openstreamxr.pcvr'
        version = $version
        target = $target
        apk = [IO.Path]::GetFileName($apk)
        apkSha256 = $hash
        bytes = (Get-Item -LiteralPath $apk).Length
        nativeLibraries = @($nativeReport)
        openxrLoader = $loaderProvenance
        inputs = @($inputs | Sort-Object | ForEach-Object {
            [ordered]@{ path = $_; sha256 = (File-Sha256 (Join-Path $project $_)) }
        })
        noticeInventorySha256 = (File-Sha256 $noticePath)
        missingLicenseTexts = @($notices.missing_license_texts)
        scope = 'Local development APK. Device installation and runtime acceptance are separate.'
        checks = @{ arm64Build = 'passed'; elfAlignment16KiB = 'passed'; apkSignature = 'passed'; zipAlignment16KiB = 'passed'; packageIdentity = 'passed' }
    } | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $artifact 'build-info.json') -Encoding utf8
    Write-Output "PCVR development APK: $apk"
}
finally {
    foreach ($name in $previousEnv.Keys) {
        [Environment]::SetEnvironmentVariable($name, $previousEnv[$name], 'Process')
    }
}
