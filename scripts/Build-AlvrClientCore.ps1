[CmdletBinding()]
param([string]$ToolchainConfig, [ValidateRange(1,16)][int]$Jobs = 2,
    [ValidateSet('Core','Adapter')][string]$Component = 'Core')
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$projectRoot = Split-Path -Parent $PSScriptRoot
if (-not $ToolchainConfig) { $ToolchainConfig = Join-Path $projectRoot '.local/toolchain.json' }
$toolchain = Get-Content -LiteralPath $ToolchainConfig -Raw | ConvertFrom-Json
$source = Get-Content -LiteralPath (Join-Path $projectRoot '.local/alvr-source.json') -Raw | ConvertFrom-Json
function Invoke-Checked {
    param([string]$Executable, [string[]]$Arguments)
    & $Executable @Arguments
    if ($LASTEXITCODE -ne 0) { throw "Build command failed: $Executable (exit $LASTEXITCODE)" }
}
$revision = (& git -C $source.sourceRoot rev-parse HEAD) -join ''
if ($LASTEXITCODE -ne 0 -or $revision -ne 'a9f6542fa507a841f40ab4f3fcb531427cd02550') { throw 'Unexpected ALVR source revision' }
$openvrRoot = Join-Path $source.sourceRoot 'openvr'
$openvrRevision = (& git -C $openvrRoot rev-parse HEAD) -join ''
if ($LASTEXITCODE -ne 0 -or $openvrRevision -ne '4c85abcb7f7f1f02adaf3812018c99fc593bc341') { throw 'Initialize the pinned OpenVR submodule before building' }
foreach ($checkedSource in @($source.sourceRoot, $openvrRoot)) {
    $sourceChanges = (& git -C $checkedSource status --porcelain --untracked-files=no) -join "`n"
    if ($LASTEXITCODE -ne 0 -or $sourceChanges) { throw 'Pinned upstream source has tracked changes; source-build provenance would be incorrect' }
}
$ndkBin = Join-Path $toolchain.androidNdkHome 'toolchains/llvm/prebuilt/windows-x86_64/bin'
$vsCmake = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/2019/BuildTools/Common7/IDE/CommonExtensions/Microsoft/CMake'
$cmake = Join-Path $vsCmake 'CMake/bin/cmake.exe'
$ninja = Join-Path $vsCmake 'Ninja/ninja.exe'
if (-not (Test-Path -LiteralPath $cmake)) { $cmake = $toolchain.cmakeExe }
if (-not $cmake -or -not (Test-Path -LiteralPath $cmake)) { throw 'CMake is required for Android audio dependencies' }

$env:CARGO_HOME = $toolchain.cargoHome
$env:RUSTUP_HOME = $toolchain.rustupHome
$env:CARGO_TARGET_DIR = Join-Path $toolchain.workRoot 'build/alvr-client-core/target'
$env:CARGO_BUILD_JOBS = [string]$Jobs
$env:ANDROID_HOME = $toolchain.androidSdkRoot
$env:ANDROID_NDK_HOME = $toolchain.androidNdkHome
$env:ANDROID_NDK_ROOT = $toolchain.androidNdkHome
$env:CMAKE = $cmake
if (Test-Path -LiteralPath $ninja) {
    $env:CMAKE_GENERATOR = 'Ninja'
    $env:CMAKE_MAKE_PROGRAM = $ninja
}
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $toolchain.androidClangExe
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS = '-C link-arg=--target=aarch64-linux-android29 -C link-arg=-Wl,-z,max-page-size=16384'
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = $toolchain.hostRustLinker
$env:CC_aarch64_linux_android = Join-Path $ndkBin 'aarch64-linux-android29-clang.cmd'
$env:CXX_aarch64_linux_android = Join-Path $ndkBin 'aarch64-linux-android29-clang++.cmd'
$env:AR_aarch64_linux_android = Join-Path $ndkBin 'llvm-ar.exe'
$env:PATH = @((Split-Path -Parent $cmake), (Split-Path -Parent $ninja), $toolchain.hostToolBin,
    (Split-Path -Parent $toolchain.cargoExe), $ndkBin, $env:PATH) -join ';'
$started = [DateTime]::UtcNow
$manifestRoot = if ($Component -eq 'Adapter') { Join-Path $projectRoot 'crates/pcvr-client' } else { $source.sourceRoot }
$packageName = if ($Component -eq 'Adapter') { 'openstreamxr-pcvr-client' } else { 'alvr_client_core' }
Invoke-Checked $toolchain.cargoExe @('build','--locked','--release','--target','aarch64-linux-android',
    '--manifest-path',(Join-Path $manifestRoot 'Cargo.toml'),'-p',$packageName,'--jobs',[string]$Jobs)
$libraryName = if ($Component -eq 'Adapter') { 'libopenstreamxr_pcvr_client.rlib' } else { 'libalvr_client_core.so' }
$library = Join-Path $env:CARGO_TARGET_DIR ('aarch64-linux-android/release/' + $libraryName)
$artifactRoot = Join-Path $projectRoot 'artifacts/pcvr'
New-Item -ItemType Directory -Path $artifactRoot -Force | Out-Null
$info = [ordered]@{
    builtAtUtc=[DateTime]::UtcNow.ToString('o'); durationSeconds=([DateTime]::UtcNow-$started).TotalSeconds
    component=if($Component -eq 'Adapter'){'OpenStreamXR PCVR client integration adapter'}else{'Unchanged upstream ALVR client core'}
    version=if($Component -eq 'Adapter'){'0.1.0'}else{'20.14.1'}; upstreamSourceRevision=$revision
    openvrRevision=$openvrRevision; target='aarch64-linux-android'; jobs=$Jobs
    library=$library; librarySha256=(Get-FileHash -LiteralPath $library -Algorithm SHA256).Hash.ToLowerInvariant()
    cargoLockSha256=(Get-FileHash -LiteralPath (Join-Path $manifestRoot 'Cargo.lock') -Algorithm SHA256).Hash.ToLowerInvariant()
    rustc=((& $toolchain.rustcExe --version)-join''); cmake=((& $cmake --version | Select-Object -First 1)-join'')
    scope='Library source-build validation only; no APK install, application launch, driver registration or claim of OpenStreamXR PCVR support'
}
if ($Component -eq 'Adapter') {
    $adapterSources = @('Cargo.toml','Cargo.lock') + @(
        Get-ChildItem -LiteralPath (Join-Path $manifestRoot 'src') -Filter '*.rs' -File -Recurse |
            ForEach-Object { [IO.Path]::GetRelativePath($manifestRoot, $_.FullName).Replace('\','/') }
    )
    $info.sourceFiles = $adapterSources | Sort-Object | ForEach-Object {
        @{path=$_;sha256=(Get-FileHash -LiteralPath (Join-Path $manifestRoot $_) -Algorithm SHA256).Hash.ToLowerInvariant()}
    }
}
$reportName = if ($Component -eq 'Adapter') { 'pcvr-client-build.json' } else { 'alvr-client-core-build.json' }
$info | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $artifactRoot $reportName) -Encoding utf8
Write-Output "$packageName ARM64 source build passed; metadata saved under artifacts/pcvr."
