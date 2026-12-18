[CmdletBinding()]
param(
    [string]$ToolchainConfig,
    [ValidateRange(1,16)][int]$Jobs = 4,
    [switch]$Offline,
    [switch]$FetchMissingNotices,
    [switch]$Tester,
    [switch]$LocalTest
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$projectRoot = Split-Path -Parent $PSScriptRoot
$workspaceRoot = Split-Path -Parent (Split-Path -Parent $projectRoot)
if (-not $ToolchainConfig) {
    $ToolchainConfig = Join-Path $projectRoot '.local/toolchain.json'
    if (-not (Test-Path -LiteralPath $ToolchainConfig)) { $ToolchainConfig = Join-Path $workspaceRoot 'work/toolchains/env.json' }
}
$toolchain = Get-Content -LiteralPath $ToolchainConfig -Raw | ConvertFrom-Json
$workRoot = if ($toolchain.workRoot) { $toolchain.workRoot } else { Join-Path $workspaceRoot 'work' }
$buildRoot = Join-Path $workRoot 'build/openstreamxr'
$artifactRoot = Join-Path $projectRoot 'artifacts'
$inventory = Join-Path $artifactRoot 'quest-unified/notice-inventory'
$keyRoot = Join-Path $workRoot 'keys'
if ($Offline -and $FetchMissingNotices) { throw '-Offline and -FetchMissingNotices are mutually exclusive.' }
if ($Tester -and $LocalTest) { throw 'Tester packages require a complete notice inventory.' }
if ($Tester) {
    if (-not $IsWindows) { throw 'The test signing key is protected by Windows DPAPI.' }
    $buildRoot = Join-Path $workRoot 'build/nerveframe-tester'
    $inventory = Join-Path $artifactRoot 'quest-tester/notice-inventory'
}
foreach ($directory in @($buildRoot, $artifactRoot, $keyRoot, $inventory)) { New-Item -ItemType Directory -Path $directory -Force | Out-Null }

function Invoke-Native {
    param([string]$Executable, [string[]]$Arguments)
    & $Executable @Arguments
    if ($LASTEXITCODE -ne 0) { throw "Command failed ($LASTEXITCODE): $Executable" }
}
function File-Sha256([string]$path) {
    (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
}

$env:JAVA_HOME = $toolchain.javaHome
$env:ANDROID_HOME = $toolchain.androidSdkRoot
$env:ANDROID_SDK_ROOT = $toolchain.androidSdkRoot
$env:ANDROID_NDK_HOME = $toolchain.androidNdkHome
$env:ANDROID_NDK_ROOT = $toolchain.androidNdkHome
$env:CARGO_HOME = $toolchain.cargoHome
$env:RUSTUP_HOME = $toolchain.rustupHome
$env:CARGO_TARGET_DIR = Join-Path $buildRoot 'target'
$ndkBin = Join-Path $toolchain.androidNdkHome 'toolchains/llvm/prebuilt/windows-x86_64/bin'
$vsCmake = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/2019/BuildTools/Common7/IDE/CommonExtensions/Microsoft/CMake'
$cmake = Join-Path $vsCmake 'CMake/bin/cmake.exe'
$ninja = Join-Path $vsCmake 'Ninja/ninja.exe'
if (-not (Test-Path -LiteralPath $cmake)) { $cmake = $toolchain.cmakeExe }
if (-not $cmake -or -not (Test-Path -LiteralPath $cmake)) { throw 'CMake is required for the Oboe Android audio build.' }
$env:CMAKE = $cmake
if (Test-Path -LiteralPath $ninja) {
    $env:CMAKE_GENERATOR = 'Ninja'
    $env:CMAKE_MAKE_PROGRAM = $ninja
}
$env:PATH = @((Split-Path -Parent $cmake), (Split-Path -Parent $ninja), (Join-Path $toolchain.javaHome 'bin'),
    $toolchain.hostToolBin, (Split-Path $toolchain.cargoExe), $ndkBin, $env:PATH) -join ';'
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $toolchain.androidClangExe
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = if ($toolchain.hostRustLinker) { $toolchain.hostRustLinker } else {
    Join-Path $toolchain.rustupHome 'toolchains/stable-x86_64-pc-windows-gnu/lib/rustlib/x86_64-pc-windows-gnu/bin/self-contained/x86_64-w64-mingw32-gcc.exe'
}
$env:CC_aarch64_linux_android = Join-Path $ndkBin 'aarch64-linux-android29-clang.cmd'
$env:CXX_aarch64_linux_android = Join-Path $ndkBin 'aarch64-linux-android29-clang++.cmd'
$env:AR_aarch64_linux_android = Join-Path $ndkBin 'llvm-ar.exe'
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS = '-C link-arg=--target=aarch64-linux-android29 -C link-arg=-Wl,-z,max-page-size=16384'

$target = 'aarch64-linux-android'
if ($Tester) {
    $env:CARGO_ENCODED_RUSTFLAGS = @(
        '-C','link-arg=--target=aarch64-linux-android29','-C','link-arg=-Wl,-z,max-page-size=16384',
        "--remap-path-prefix=$env:USERPROFILE=home","--remap-path-prefix=$projectRoot=nerveframe",
        "--remap-path-prefix=$workRoot=build","--remap-path-prefix=$($toolchain.cargoHome)=cargo",'-Cstrip=symbols'
    ) -join [char]31
    # cc-rs splits CFLAGS on whitespace, cover the users directory instead.
    $env:CFLAGS_aarch64_linux_android = "-ffile-prefix-map=$(Split-Path -Parent $env:USERPROFILE)=home"
    $env:CXXFLAGS_aarch64_linux_android = $env:CFLAGS_aarch64_linux_android
}
$cargoFlags = @('--locked', '--manifest-path', (Join-Path $projectRoot 'Cargo.toml'))
if ($Offline) { $cargoFlags += '--offline' }
Invoke-Native $toolchain.cargoExe (@('build', '--release', '--target', $target, '--jobs', [string]$Jobs) + $cargoFlags)

$appLibrary = Join-Path $env:CARGO_TARGET_DIR "$target/release/libopenstreamxr_smoke.so"
$loaderRoot = Join-Path $workRoot 'deps/openxr-loader'
$loaderLibrary = Join-Path $loaderRoot 'libopenxr_loader.so'
$loaderAar = Join-Path $loaderRoot 'openxr_loader_for_android-1.1.65.aar'
$provenancePath = Join-Path $loaderRoot 'provenance.json'
if (-not ((Test-Path -LiteralPath $loaderLibrary) -and (Test-Path -LiteralPath $loaderAar) -and
    (Test-Path -LiteralPath $provenancePath))) {
    if ($Offline) { throw 'The pinned OpenXR loader is missing from the local cache.' }
    Invoke-Native $toolchain.pythonExe @((Join-Path $PSScriptRoot 'fetch_openxr_loader.py'), '--destination', $loaderRoot)
}
$loaderProvenance = Get-Content -LiteralPath $provenancePath -Raw | ConvertFrom-Json
if ($loaderProvenance.version -ne '1.1.65' -or $loaderProvenance.sha256 -ne (File-Sha256 $loaderAar) -or
    $loaderProvenance.arm64LibrarySha256 -ne (File-Sha256 $loaderLibrary)) {
    throw 'OpenXR loader or AAR hash does not match the cached provenance.'
}

$readelf = Join-Path $ndkBin 'llvm-readelf.exe'
$androidStubs = Join-Path (Split-Path -Parent $ndkBin) 'sysroot/usr/lib/aarch64-linux-android/29'
$availableLibraries = @(Get-ChildItem -LiteralPath $androidStubs -File -Filter '*.so' -Name)
$availableLibraries += [IO.Path]::GetFileName($loaderLibrary)
$nativeReport = foreach ($library in @($appLibrary, $loaderLibrary)) {
    $elf = @(Invoke-Native $readelf @('-h', '-l', '-d', '--dyn-syms', '--wide', $library))
    $elfText = $elf -join "`n"
    if ($elfText -notmatch '(?m)^\s*Class:\s+ELF64\s*$' -or
        $elfText -notmatch '(?m)^\s*Machine:\s+AArch64\s*$' -or
        $elfText -notmatch '(?m)^\s*Type:\s+DYN\s') { throw "Expected an AArch64 shared library: $library" }
    $segments = @($elf | Where-Object { $_ -match '^\s*LOAD\s+' })
    if (-not $segments -or @($segments | Where-Object {
        $alignment = ($_ -split '\s+')[-1]
        $alignment -notmatch '^0x[0-9a-f]+$' -or [Convert]::ToUInt64($alignment.Substring(2), 16) -lt 16384
    }).Count) { throw "ELF LOAD segment lacks 16 KiB alignment: $library" }
    $needed = @([regex]::Matches($elfText, '\(NEEDED\).*?\[([^\]]+)\]') | ForEach-Object { $_.Groups[1].Value })
    $unpackaged = @($needed | Where-Object { $_ -cnotin $availableLibraries })
    if ($unpackaged.Count) { throw "Unpackaged native dependency of $library ($($unpackaged -join ', '))." }
    if ($library -eq $appLibrary -and
        $elfText -notmatch '(?m)\bGLOBAL\s+DEFAULT\s+\d+\s+ANativeActivity_onCreate\s*$') {
        throw 'NativeActivity entry point is missing from the dynamic symbol table.'
    }
    [ordered]@{ name = [IO.Path]::GetFileName($library); sha256 = (File-Sha256 $library); needed = $needed }
}

$metadata = Join-Path $buildRoot 'cargo-metadata-android.json'
Invoke-Native $toolchain.cargoExe (@('metadata', '--format-version', '1', '--filter-platform', $target) + $cargoFlags) |
    Set-Content -LiteralPath $metadata -Encoding utf8NoBOM
# Seed only upstream evidence. The collector checks its source revision and file hashes again.
$noticeCaches = @(
    (Join-Path $projectRoot 'third_party/cargo'),
    (Join-Path $artifactRoot 'quest-unified/notice-inventory/third_party/cargo'),
    (Join-Path $artifactRoot 'pcvr/quest-preview/notice-inventory/third_party/cargo')
)
foreach ($cache in $noticeCaches) {
    if (-not (Test-Path -LiteralPath $cache)) { continue }
    foreach ($package in (Get-ChildItem -LiteralPath $cache -Directory)) {
        $cachedIndex = Join-Path $package.FullName 'upstream-sources.json'
        $destination = Join-Path $inventory "third_party/cargo/$($package.Name)"
        if (-not (Test-Path -LiteralPath $cachedIndex) -or
            (Test-Path -LiteralPath (Join-Path $destination 'upstream-sources.json'))) { continue }
        New-Item -ItemType Directory -Path $destination -Force | Out-Null
        foreach ($entry in @('upstream', 'upstream-evidence', 'upstream-sources.json')) {
            $source = Join-Path $package.FullName $entry
            if (Test-Path -LiteralPath $source) { Copy-Item -LiteralPath $source -Destination $destination -Recurse -Force }
        }
    }
}
$collectArgs = @((Join-Path $PSScriptRoot 'collect_licenses.py'), '--metadata', $metadata,
    '--loader-aar', $loaderAar, '--project-root', $inventory, '--scope', 'android-arm64',
    '--external-notice-manifest', (Join-Path $projectRoot 'third_party/alvr-build-inputs/provenance.json'),
    '--oboe-notice-manifest', (Join-Path $projectRoot 'third_party/oboe-vendor/provenance.json'))
if ($FetchMissingNotices) { $collectArgs += '--fetch-missing' }
& $toolchain.pythonExe @collectArgs
$noticeExit = $LASTEXITCODE
$noticePath = Join-Path $inventory 'third_party/dependencies.json'
if ($noticeExit -notin @(0, 2) -or -not (Test-Path -LiteralPath $noticePath)) { throw 'Notice collection failed.' }
$notices = Get-Content -LiteralPath $noticePath -Raw | ConvertFrom-Json
if ($notices.cargo_metadata_sha256 -ne (File-Sha256 $metadata)) { throw 'Notice inventory is stale.' }
if ($noticeExit -ne 0 -and -not $LocalTest) {
    throw 'Notice inventory has gaps. See artifacts/quest-unified/notice-inventory/THIRD_PARTY.md. For local device tests only, pass -LocalTest.'
}
$aapt2 = Join-Path $toolchain.buildToolsDir 'aapt2.exe'
$zipalign = Join-Path $toolchain.buildToolsDir 'zipalign.exe'
$apksigner = Join-Path $toolchain.buildToolsDir 'apksigner.bat'
$androidJar = if ($toolchain.androidPlatformJar) { $toolchain.androidPlatformJar } else {
    Join-Path $toolchain.androidSdkRoot 'platforms/android-34/android.jar'
}
$baseApk = Join-Path $buildRoot 'base.apk'
$unalignedApk = Join-Path $buildRoot 'unaligned.apk'
$alignedApk = Join-Path $buildRoot 'aligned.apk'
$signedApk = Join-Path $buildRoot 'signed.apk'
$manifestPath = Join-Path $projectRoot 'AndroidManifest.xml'
[xml]$manifest = Get-Content -LiteralPath $manifestPath -Raw
$packageName = $manifest.manifest.package
$versionName = $manifest.manifest.GetAttribute('versionName', 'http://schemas.android.com/apk/res/android')
$versionCode = $manifest.manifest.GetAttribute('versionCode', 'http://schemas.android.com/apk/res/android')
if ($packageName -ne 'org.openstreamxr.desktop' -or $versionName -notmatch '^[0-9A-Za-z.+_-]+$' -or
    $versionCode -notmatch '^\d+$') { throw 'Unexpected NERVEFRAME manifest identity' }
$apkPath = Join-Path $artifactRoot "nerveframe-$versionName-arm64-debug.apk"
if ($Tester) {
    $manifestPath = Join-Path $buildRoot 'AndroidManifest.xml'
    $manifest.manifest.application.SetAttribute('debuggable','http://schemas.android.com/apk/res/android','false') | Out-Null
    $manifest.Save($manifestPath)
    $apkPath = Join-Path $artifactRoot "NERVEFRAME-Quest-$versionName-arm64.apk"
}
Invoke-Native $aapt2 @('link', '-o', $baseApk, '--manifest', $manifestPath, '-I', $androidJar, '--min-sdk-version', '29', '--target-sdk-version', '34')
Invoke-Native $toolchain.pythonExe @((Join-Path $PSScriptRoot 'package_apk.py'), '--base', $baseApk,
    '--app-library', $appLibrary, '--loader-library', $loaderLibrary, '--notices-root', $inventory, '--output', $unalignedApk)
Invoke-Native $zipalign @('-P', '16', '-f', '4', $unalignedApk, $alignedApk)

if ($Tester) {
    $keystore = Join-Path $keyRoot 'nerveframe-tester.p12'
    $protected = Join-Path $keyRoot 'nerveframe-tester.dpapi'
    if ([IO.File]::Exists($keystore) -and ![IO.File]::Exists($protected)) { throw 'Restore the matching signing credential before continuing.' }
    if (![IO.File]::Exists($protected)) {
        $secret = ConvertTo-SecureString ([Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(32))) -AsPlainText -Force
        [IO.File]::WriteAllText($protected, (ConvertFrom-SecureString $secret))
    }
    $secret = ConvertTo-SecureString ([IO.File]::ReadAllText($protected))
    try {
        $env:NF_SIGNING_PASSWORD = ([pscredential]::new('tester',$secret)).GetNetworkCredential().Password
        if (![IO.File]::Exists($keystore)) {
            Invoke-Native (Join-Path $toolchain.javaHome 'bin/keytool.exe') @('-genkeypair','-keystore',$keystore,'-storetype','PKCS12','-storepass:env','NF_SIGNING_PASSWORD','-alias','nerveframe','-keyalg','RSA','-keysize','3072','-validity','10000','-dname','CN=NERVEFRAME Test Channel','-noprompt')
        }
        Invoke-Native $apksigner @('sign','--ks',$keystore,'--ks-pass','env:NF_SIGNING_PASSWORD','--ks-key-alias','nerveframe','--out',$signedApk,$alignedApk)
    } finally { Remove-Item Env:NF_SIGNING_PASSWORD -ErrorAction SilentlyContinue }
} else {
$keystore = Join-Path $keyRoot 'openstreamxr-development.p12'
if (-not (Test-Path -LiteralPath $keystore)) {
    Invoke-Native (Join-Path $toolchain.javaHome 'bin/keytool.exe') @('-genkeypair', '-keystore', $keystore, '-storetype', 'PKCS12', '-storepass', 'android', '-keypass', 'android', '-alias', 'androiddebugkey', '-keyalg', 'RSA', '-keysize', '2048', '-validity', '10000', '-dname', 'CN=OpenStreamXR Development', '-noprompt')
}
Invoke-Native $apksigner @('sign', '--ks', $keystore, '--ks-pass', 'pass:android', '--ks-key-alias', 'androiddebugkey', '--out', $signedApk, $alignedApk)
}
Invoke-Native $apksigner @('verify', '--verbose', '--print-certs', $signedApk)
Invoke-Native $zipalign @('-c', '-P', '16', '4', $signedApk)
$badging = @(Invoke-Native $aapt2 @('dump', 'badging', $signedApk))
$badgingText = $badging -join "`n"
if ($Tester -and $badgingText -match '(?m)^application-debuggable') { throw 'Tester APK must not be debuggable.' }
$launchers = @($badging | Where-Object { $_ -match '^launchable-activity:' })
if (-not $badgingText.Contains("package: name='$packageName' versionCode='$versionCode' versionName='$versionName'") -or
    $badgingText -notmatch "(?m)^application: label='NERVEFRAME' icon=" -or
    $badgingText -notmatch "(?m)^native-code: 'arm64-v8a'\s*$" -or $launchers.Count -ne 1 -or
    $launchers[0] -notmatch "^launchable-activity: name='android.app.NativeActivity'") { throw 'Unexpected APK identity, launcher or ABI.' }
Copy-Item -LiteralPath $signedApk -Destination $apkPath -Force
$outputBase = if($Tester){ "nerveframe-$versionName-tester" } else { "nerveframe-$versionName" }
$badging | Set-Content -LiteralPath (Join-Path $artifactRoot "$outputBase-apk-badging.txt") -Encoding utf8
$hash = File-Sha256 $apkPath
"$hash  $([IO.Path]::GetFileName($apkPath))" | Set-Content -LiteralPath "$apkPath.sha256" -Encoding ascii
$buildInfo = [ordered]@{
    builtAtUtc = [DateTime]::UtcNow.ToString('o')
    package = $packageName
    version = $versionName
    versionCode = [int]$versionCode
    target = $target
    sha256 = $hash
    bytes = (Get-Item -LiteralPath $apkPath).Length
    nativeLibraries = @($nativeReport)
    cargoLockSha256 = File-Sha256 (Join-Path $projectRoot 'Cargo.lock')
    rustc = ((& $toolchain.rustcExe --version) -join '')
    openxrLoader = $loaderProvenance
    noticeInventorySha256 = File-Sha256 $noticePath
    missingLicenseTexts = @($notices.missing_license_texts)
    signing = 'Local development certificate; not a release signing key'
    checks = @{rustAndroidBuild='passed'; apkSignature='passed'; zipAlignment16K='passed'; elfAlignment16K='passed'; packageIdentity='passed'; singleNativeLauncher='passed'; arm64Libraries='passed'}
}
if ($Tester) { $buildInfo.signing='NERVEFRAME Test Channel. Separate from local development signing.' }
$buildInfo | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $artifactRoot "$outputBase-build-info.json") -Encoding utf8
Write-Output "APK ready: $apkPath"
