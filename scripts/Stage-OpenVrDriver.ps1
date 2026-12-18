# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
[CmdletBinding()]
param([string]$AlvrToolchainConfig, [switch]$LoopbackManagement, [switch]$PassThru)

$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$artifactDirectory = if ($LoopbackManagement) { 'artifacts/pcvr/windows-loopback' } else { 'artifacts/pcvr/windows' }
$artifactRoot = Join-Path $projectRoot $artifactDirectory
if (-not $AlvrToolchainConfig) { $AlvrToolchainConfig = Join-Path $projectRoot '.local/alvr-windows-toolchain.json' }
$config = Get-Content -LiteralPath $AlvrToolchainConfig -Raw | ConvertFrom-Json
$build = Get-Content -LiteralPath (Join-Path $artifactRoot 'build-info.json') -Raw | ConvertFrom-Json
$pe = Get-Content -LiteralPath (Join-Path $artifactRoot 'pe-verification.json') -Raw | ConvertFrom-Json
$sourcePin = 'a9f6542fa507a841f40ab4f3fcb531427cd02550'
$openvrPin = '4c85abcb7f7f1f02adaf3812018c99fc593bc341'
$manifestRelative = 'alvr/xtask/resources/driver.vrdrivermanifest'
$openvrDllRelative = 'bin/win64/openvr_api.dll'
$source = (Resolve-Path -LiteralPath $config.sourceRoot).Path
$openvr = Join-Path $source 'openvr'

function Assert-PinnedFiles([string]$Repository, [string]$Revision, [string[]]$Files) {
    $head = & git -C $Repository rev-parse HEAD
    if ($LASTEXITCODE -ne 0 -or $head -cne $Revision) { throw "Unexpected source revision in $Repository" }
    & git -C $Repository diff --quiet HEAD -- @Files
    if ($LASTEXITCODE -ne 0) { throw "Staging inputs differ from pinned source in $Repository" }
}

function Read-Sha256([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

if ($build.exitCode -ne 0 -or $build.target -cne 'x86_64-pc-windows-msvc' -or $build.gpl -ne $false -or
    $build.sourceRevision -cne $sourcePin -or $build.openvrRevision -cne $openvrPin -or
    $pe.sourceRevision -cne $sourcePin -or $pe.openvrRevision -cne $openvrPin -or
    -not $pe.peSignatureValid -or -not $pe.amd64 -or -not $pe.isDll -or -not $pe.hmdDriverFactoryExported -or
    $pe.ffmpegOrX264Imports.Count -ne 0 -or $build.artifactSha256 -cne $pe.sha256 -or
    $pe.sha256 -cnotmatch '^[0-9a-f]{64}$') {
    throw 'Build metadata does not describe the verified Windows driver. Run Build-AlvrWindowsDriver.ps1.'
}

$managementBind = $null
$managementPatchSha256 = $null
if ($LoopbackManagement) {
    $patchPath = Join-Path $projectRoot 'third_party/patches/alvr-20.14.1-management-loopback.patch'
    if ($build.variant -cne 'loopback-management' -or $pe.variant -cne $build.variant -or
        $build.managementBindAddress -cne '127.0.0.1' -or $pe.managementBindAddress -cne $build.managementBindAddress -or
        $build.patchSha256 -cne (Read-Sha256 $patchPath) -or $pe.patchSha256 -cne $build.patchSha256) {
        throw 'Expected matching verified loopback management metadata. Run Build-AlvrWindowsDriver.ps1 -LoopbackManagement.'
    }
    $managementBind = $build.managementBindAddress
    $managementPatchSha256 = $build.patchSha256
}

Assert-PinnedFiles $source $sourcePin @($manifestRelative, 'LICENSE')
Assert-PinnedFiles $openvr $openvrPin @($openvrDllRelative, 'LICENSE')
$manifestPath = Join-Path $source $manifestRelative
$manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
if ($manifest.name -cne 'alvr_server') { throw 'Unexpected OpenVR driver name.' }

$openvrDll = Join-Path $openvr $openvrDllRelative
if ((Read-Sha256 $pe.artifact) -cne $pe.sha256 -or (Read-Sha256 $openvrDll) -cne $pe.openvrApi.sha256) {
    throw 'Driver or OpenVR API DLL differs from the verified build.'
}

$runtimeDlls = @('MSVCP140.dll', 'VCRUNTIME140.dll', 'VCRUNTIME140_1.dll')
if (-not [Environment]::Is64BitProcess) { throw 'Run staging from 64-bit PowerShell.' }
foreach ($dll in $runtimeDlls) {
    if (-not (Test-Path -LiteralPath (Join-Path ([Environment]::SystemDirectory) $dll) -PathType Leaf)) {
        throw "System runtime $dll is missing. This preview requires the installed x64 Visual C++ runtime."
    }
}

$driverRoot = Join-Path $artifactRoot ('driver-preview-' + $pe.sha256.Substring(0, 12))
$files = [ordered]@{
    'driver.vrdrivermanifest' = $manifestPath
    'bin/win64/driver_alvr_server.dll' = $pe.artifact
    'bin/win64/openvr_api.dll' = $openvrDll
    'notices/ALVR-LICENSE.txt' = Join-Path $source 'LICENSE'
    'notices/OpenVR-LICENSE.txt' = Join-Path $openvr 'LICENSE'
}
$hashes = [ordered]@{}
foreach ($relativePath in $files.Keys) {
    $inputPath = $files[$relativePath]
    $destination = Join-Path $driverRoot $relativePath
    $hash = Read-Sha256 $inputPath
    New-Item -ItemType Directory -Path (Split-Path -Parent $destination) -Force | Out-Null
    if (-not (Test-Path -LiteralPath $destination)) {
        [IO.File]::Copy($inputPath, $destination)
    }
    if ((Read-Sha256 $destination) -cne $hash) { throw "Staged file differs from its source: $relativePath" }
    $hashes[$relativePath] = $hash
}

[ordered]@{
    scope = 'Local staging only. No SteamVR registration, driver loading or distribution approval.'
    driverName = $manifest.name
    sourceRevision = $sourcePin
    openvrRevision = $openvrPin
    managementBind = $managementBind
    managementPatchSha256 = $managementPatchSha256
    systemRuntimeDlls = $runtimeDlls
    files = $hashes
} | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $driverRoot 'stage-info.json') -Encoding utf8
if ($PassThru) { $driverRoot }
else { Write-Output "OpenVR driver staged for local validation: $driverRoot" }
