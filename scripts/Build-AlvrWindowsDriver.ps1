# SPDX-License-Identifier: MIT OR Apache-2.0
[CmdletBinding()]
param([string]$ToolchainConfig, [string]$AlvrToolchainConfig, [switch]$LoopbackManagement)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$projectRoot = Split-Path -Parent $PSScriptRoot
if (-not $ToolchainConfig) { $ToolchainConfig = Join-Path $projectRoot '.local/toolchain.json' }
if (-not $AlvrToolchainConfig) { $AlvrToolchainConfig = Join-Path $projectRoot '.local/alvr-windows-toolchain.json' }
$toolchain = Get-Content -LiteralPath $ToolchainConfig -Raw | ConvertFrom-Json
$driver = Get-Content -LiteralPath $AlvrToolchainConfig -Raw | ConvertFrom-Json
$sourcePin = 'a9f6542fa507a841f40ab4f3fcb531427cd02550'
$openvrPin = '4c85abcb7f7f1f02adaf3812018c99fc593bc341'
$target = 'x86_64-pc-windows-msvc'

function Require-Path([string]$Path, [string]$Description) {
    if (-not $Path -or -not (Test-Path -LiteralPath $Path)) { throw "Missing $Description. Configure local prerequisites first; this script installs nothing." }
}
function Read-Git([string]$Root, [string[]]$GitArguments) {
    $output = @(& git -C $Root @GitArguments)
    if ($LASTEXITCODE -ne 0) { throw "Git verification failed in $Root" }
    return $output
}
function Assert-SourcePins {
    $revision = (Read-Git $driver.sourceRoot @('rev-parse','HEAD')) -join ''
    $openvrRevision = (Read-Git $openvrRoot @('rev-parse','HEAD')) -join ''
    $gitlink = (Read-Git $driver.sourceRoot @('ls-tree','HEAD','openvr')) -join ''
    if ($revision -ne $sourcePin -or $openvrRevision -ne $openvrPin -or
        $gitlink -notmatch ('^160000 commit ' + $openvrPin + '\s+openvr$')) {
        throw 'ALVR/OpenVR checkout differs from the pinned 20.14.1 source and submodule.'
    }
    if (@(Read-Git $driver.sourceRoot @('status','--porcelain','--untracked-files=no')).Count -or
        @(Read-Git $openvrRoot @('status','--porcelain','--untracked-files=no')).Count) {
        throw 'Tracked upstream source changed; refusing to label this an unmodified source build.'
    }
}
function Assert-LoopbackSource {
    $status = @(Read-Git $buildSourceRoot @('status','--porcelain','--untracked-files=all','--ignore-submodules=none'))
    $changedLines = @(Read-Git $buildSourceRoot @('diff','--no-ext-diff','--no-color','--unified=0','HEAD','--',$webSource) |
        Where-Object { $_ -match '^[+-](?![+-])' })
    if ((Read-Git $buildSourceRoot @('rev-parse','HEAD')) -ne $sourcePin -or
        (Read-Git $buildOpenvrRoot @('rev-parse','HEAD')) -ne $openvrPin -or
        $status.Count -ne 1 -or $status[0] -cne " M $webSource" -or $changedLines.Count -ne 2 -or
        $changedLines[0] -cne '-        "0.0.0.0".parse().unwrap(),' -or
        $changedLines[1] -cne '+        "127.0.0.1".parse().unwrap(),') {
        throw 'Loopback build checkout does not match the pinned sources and one-line patch.'
    }
    $null = Read-Git $buildSourceRoot @('apply','--reverse','--check',$patch)
}

function Initialize-LocalClone([string]$Origin, [string]$Destination, [string]$Revision) {
    if (-not (Test-Path -LiteralPath (Join-Path $Destination '.git'))) {
        $null = Read-Git $Origin @('-c','core.longpaths=true','clone','--shared','--no-tags','--',$Origin,$Destination)
    }
    if ((Read-Git $Destination @('rev-parse','HEAD')) -ne $Revision) {
        throw "Unexpected revision in isolated checkout $Destination"
    }
}

if ($driver.sourceCommit -ne $sourcePin -or $driver.openvrCommit -ne $openvrPin -or
    $driver.target -ne $target -or $driver.gpl -ne $false) { throw 'Unexpected ALVR Windows toolchain pins, target or GPL setting.' }
foreach ($property in @('workRoot','cargoHome','rustupHome','cargoExe','rustcExe','hostRustLinker','hostToolBin')) {
    Require-Path $toolchain.$property "toolchain.$property"
}
foreach ($property in @('sourceRoot','vsRoot','cl','link','libclangPath')) { Require-Path $driver.$property "ALVR toolchain.$property" }
$openvrRoot = Join-Path $driver.sourceRoot 'openvr'
Require-Path (Join-Path $openvrRoot 'headers/openvr_driver.h') 'pinned OpenVR headers'
Require-Path (Join-Path $openvrRoot 'lib/win64/openvr_api.lib') 'pinned OpenVR import library'
Assert-SourcePins

# Check the configured cache before invoking a rustup proxy. No rustup command
# or automatic installation is needed; an absent component is a preflight error.
$settings = Get-Content -LiteralPath (Join-Path $toolchain.rustupHome 'settings.toml') -Raw
$defaultMatch = [regex]::Match($settings, '(?m)^default_toolchain\s*=\s*"([^"/\\]+)"')
if (-not $defaultMatch.Success) { throw 'Configured rustup cache has no explicit default toolchain.' }
$cachedToolchain = $defaultMatch.Groups[1].Value
$cachedRoot = Join-Path $toolchain.rustupHome ('toolchains/' + $cachedToolchain)
Require-Path (Join-Path $cachedRoot 'bin/rustc.exe') 'already installed Rust compiler'
Require-Path (Join-Path $cachedRoot "lib/rustlib/$target/lib") 'already installed MSVC Rust standard library target'
$workRoot = [IO.Path]::GetFullPath($toolchain.workRoot).TrimEnd('\','/')
$targetDir = [IO.Path]::GetFullPath($driver.cargoTargetDir)
if (-not $targetDir.StartsWith($workRoot + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
    throw 'The ALVR Cargo target directory must stay inside the configured work cache.'
}
$libclang = Join-Path $driver.libclangPath 'libclang.dll'
$dllPin = @($driver.extractedDlls | Where-Object { [IO.Path]::GetFullPath($_.path) -eq [IO.Path]::GetFullPath($libclang) })
Require-Path $libclang 'configured libclang DLL'
if ($dllPin.Count -ne 1 -or (Get-FileHash -LiteralPath $libclang -Algorithm SHA256).Hash.ToLowerInvariant() -ne $dllPin[0].sha256) {
    throw 'libclang DLL differs from its recorded extraction hash.'
}
$devShell = Join-Path $driver.vsRoot 'Common7/Tools/Microsoft.VisualStudio.DevShell.dll'
Require-Path $devShell 'Visual Studio developer environment module'
$variant = 'upstream'
$patchSha256 = $null
$managementBindAddress = '0.0.0.0'
$buildSourceRoot = $driver.sourceRoot
$artifactRoot = Join-Path $projectRoot 'artifacts/pcvr/windows'
if ($LoopbackManagement) {
    $variant = 'loopback-management'
    $managementBindAddress = '127.0.0.1'
    $artifactRoot = Join-Path $projectRoot 'artifacts/pcvr/windows-loopback'
    $webSource = 'alvr/server_core/src/web_server.rs'
    $patch = Join-Path $projectRoot 'third_party/patches/alvr-20.14.1-management-loopback.patch'
    $patchSha256 = (Get-FileHash -LiteralPath $patch -Algorithm SHA256).Hash.ToLowerInvariant()
    $variantRoot = Join-Path $workRoot ('build/alvr-loopback-' + $patchSha256.Substring(0,12))
    $buildSourceRoot = Join-Path $variantRoot 'src'
    $buildOpenvrRoot = Join-Path $buildSourceRoot 'openvr'
    $targetDir = Join-Path $variantRoot 'target'
    New-Item -ItemType Directory -Path $variantRoot -Force | Out-Null
    Initialize-LocalClone $driver.sourceRoot $buildSourceRoot $sourcePin
    Initialize-LocalClone $openvrRoot $buildOpenvrRoot $openvrPin
    if (-not @(Read-Git $buildSourceRoot @('status','--porcelain','--untracked-files=all')).Count) {
        $null = Read-Git $buildSourceRoot @('apply','--check',$patch)
        $null = Read-Git $buildSourceRoot @('apply',$patch)
    }
    Assert-LoopbackSource
}
New-Item -ItemType Directory -Path $artifactRoot -Force | Out-Null
$started = [DateTime]::UtcNow
$logPath = Join-Path $artifactRoot ('build-' + $started.ToString('yyyyMMddTHHmmssZ') + '.log')
$arguments = @('build','--locked','--release','--target',$target,'-p','alvr_server_openvr','--no-default-features','-j','2')
$environmentBefore = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::OrdinalIgnoreCase)
Get-ChildItem Env: | ForEach-Object { $environmentBefore[$_.Name] = $_.Value }
try {
    Import-Module $devShell
    Enter-VsDevShell -VsInstallPath $driver.vsRoot -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64 -no_logo'
    $env:CARGO_HOME = $toolchain.cargoHome
    $env:RUSTUP_HOME = $toolchain.rustupHome
    $env:RUSTUP_TOOLCHAIN = $cachedToolchain
    $env:CARGO_TARGET_DIR = $targetDir
    if ($LoopbackManagement) {
        $env:CARGO_BUILD_BUILD_DIR = $targetDir
        $env:ALVR_ROOT_DIR = $null
    }
    $env:CARGO_BUILD_JOBS = '2'
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = $toolchain.hostRustLinker
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = $driver.link
    $env:LIBCLANG_PATH = $driver.libclangPath
    $env:CC_x86_64_pc_windows_msvc = $driver.cl
    $env:CXX_x86_64_pc_windows_msvc = $driver.cl
    $env:RUSTFLAGS = $null
    $env:CARGO_ENCODED_RUSTFLAGS = $null
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $null
    $env:PATH = @((Split-Path -Parent $toolchain.cargoExe), $env:PATH, $toolchain.hostToolBin) -join ';'
    Push-Location -LiteralPath $buildSourceRoot
    try {
        & $toolchain.cargoExe @arguments 2>&1 | Tee-Object -FilePath $logPath
        $buildExit = $LASTEXITCODE
    } finally { Pop-Location }
    $binary = Join-Path $targetDir "$target/release/alvr_server_openvr.dll"
    $info = [ordered]@{
        startedAtUtc=$started.ToString('o'); builtAtUtc=[DateTime]::UtcNow.ToString('o')
        durationSeconds=([DateTime]::UtcNow-$started).TotalSeconds; exitCode=$buildExit
        component=if ($LoopbackManagement) {'ALVR Windows OpenVR driver with loopback management'} else {'Unchanged upstream ALVR Windows OpenVR driver'}
        version='20.14.1'
        variant=$variant; managementBindAddress=$managementBindAddress; patchSha256=$patchSha256
        sourceRoot=$driver.sourceRoot; sourceRevision=$sourcePin; openvrRevision=$openvrPin
        buildSourceRoot=$buildSourceRoot
        target=$target; jobs=2; gpl=$false; command=$arguments; log=$logPath; artifact=$binary
        cargoLockSha256=(Get-FileHash -LiteralPath (Join-Path $driver.sourceRoot 'Cargo.lock') -Algorithm SHA256).Hash.ToLowerInvariant()
        rustc=((& $toolchain.rustcExe --version)-join''); configuredRustToolchain=$cachedToolchain
        vsRoot=$driver.vsRoot; cl=$driver.cl; clFileVersion=(Get-Item -LiteralPath $driver.cl).VersionInfo.FileVersion
        windowsSdkVersion=$env:WindowsSDKVersion; vcToolsVersion=$env:VCToolsVersion
        libclang=@{path=$libclang;sha256=$dllPin[0].sha256;archive=$driver.llvmArchive}
        registered=$false; loaded=$false; dashboardBuilt=$false
        scope='Build and static PE validation only; no driver registration, DLL loading or game compatibility claim'
    }
    $info | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath (Join-Path $artifactRoot 'build-info.json') -Encoding utf8
    if ($buildExit -ne 0) { throw "ALVR Windows driver build failed (exit $buildExit); see $logPath" }
    Require-Path $binary 'newly built driver DLL'
    Assert-SourcePins
    if ($LoopbackManagement) { Assert-LoopbackSource }
    $exports = @(& $driver.link /dump /exports $binary 2>&1)
    if ($LASTEXITCODE -ne 0) { throw 'Cannot inspect driver exports.' }
    $imports = @(& $driver.link /dump /dependents $binary 2>&1)
    if ($LASTEXITCODE -ne 0) { throw 'Cannot inspect driver imports.' }
    $exports | Set-Content -LiteralPath (Join-Path $artifactRoot 'exports.txt') -Encoding utf8
    $imports | Set-Content -LiteralPath (Join-Path $artifactRoot 'imports.txt') -Encoding utf8
    $bytes = [IO.File]::ReadAllBytes($binary)
    if ($bytes.Length -lt 64) { throw 'Driver has no complete PE header.' }
    $pe = [BitConverter]::ToUInt32($bytes,0x3c)
    if ($pe -gt $bytes.Length-24) { throw 'Driver PE header is outside the file.' }
    $dlls = @($imports | ForEach-Object { if ($_ -match '^\s+([A-Za-z0-9_.-]+\.dll)\s*$') { $Matches[1] } } | Sort-Object -Unique)
    $openvrDll = Join-Path $openvrRoot 'bin/win64/openvr_api.dll'
    $verification = [ordered]@{
        artifact=$binary; sha256=(Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash.ToLowerInvariant(); bytes=$bytes.Length
        peSignatureValid=([Text.Encoding]::ASCII.GetString($bytes,$pe,4) -eq "PE`0`0")
        amd64=([BitConverter]::ToUInt16($bytes,$pe+4) -eq 0x8664)
        isDll=(([BitConverter]::ToUInt16($bytes,$pe+22) -band 0x2000) -ne 0)
        hmdDriverFactoryExported=(@($exports | Where-Object { $_ -match '\bHmdDriverFactory\b' }).Count -eq 1)
        importDlls=$dlls; ffmpegOrX264Imports=@($dlls | Where-Object { $_ -match '(?i)avcodec|avutil|avformat|swscale|x264|x265' })
        # sourceTrackedClean describes the original checkout, which is verified independently.
        sourceTrackedClean=$true; sourceRevision=$sourcePin; openvrRevision=$openvrPin
        variant=$variant; managementBindAddress=$managementBindAddress; patchSha256=$patchSha256
        openvrApi=@{path=$openvrDll;sha256=(Get-FileHash -LiteralPath $openvrDll -Algorithm SHA256).Hash.ToLowerInvariant()}
        registered=$false; loaded=$false; runtimeTest='Not performed'
    }
    $verification | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $artifactRoot 'pe-verification.json') -Encoding utf8
    if (-not $verification.peSignatureValid -or -not $verification.amd64 -or -not $verification.isDll -or
        -not $verification.hmdDriverFactoryExported -or $verification.ffmpegOrX264Imports.Count) { throw 'Driver failed static PE acceptance.' }
    $info.artifactSha256 = $verification.sha256
    $info.artifactBytes = $verification.bytes
    $info.peVerification = Join-Path $artifactRoot 'pe-verification.json'
    $info | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath (Join-Path $artifactRoot 'build-info.json') -Encoding utf8
    Write-Output "ALVR Windows driver source build and PE validation passed. Metadata: $artifactRoot"
} finally {
    # Restore the caller's process environment, including all variables added by
    # VS DevShell. Never write User/Machine PATH, registry or rustup settings.
    foreach ($item in @(Get-ChildItem Env:)) {
        if (-not $environmentBefore.ContainsKey($item.Name)) { Remove-Item -LiteralPath ('Env:' + $item.Name) }
    }
    foreach ($name in $environmentBefore.Keys) { [Environment]::SetEnvironmentVariable($name,$environmentBefore[$name],'Process') }
}
