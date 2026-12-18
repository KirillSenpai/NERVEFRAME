[CmdletBinding()]
param([string]$ToolchainConfig, [switch]$SkipTests, [string]$ArtifactDirectory)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$projectRoot = Split-Path -Parent $PSScriptRoot
if (-not $ArtifactDirectory) { $ArtifactDirectory = Join-Path $projectRoot 'artifacts/windows-host' }
$artifactRoot = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($ArtifactDirectory)
if (-not $ToolchainConfig) { $ToolchainConfig = Join-Path $projectRoot '.local/toolchain.json' }
$toolchain = Get-Content -LiteralPath $ToolchainConfig -Raw | ConvertFrom-Json
$env:CARGO_HOME = $toolchain.cargoHome
$env:RUSTUP_HOME = $toolchain.rustupHome
$env:CARGO_TARGET_DIR = Join-Path $toolchain.workRoot 'build/openstreamxr/target'
$env:PATH = @($toolchain.hostToolBin, (Split-Path $toolchain.cargoExe), $env:PATH) -join ';'
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = $toolchain.hostRustLinker
function Invoke-Cargo {
    param([string[]]$Arguments)
    & $toolchain.cargoExe @Arguments
    if ($LASTEXITCODE -ne 0) { throw "Cargo failed with exit code $LASTEXITCODE" }
}
Push-Location $projectRoot
try {
    if (-not $SkipTests) {
        Invoke-Cargo @('test','--locked','--target','x86_64-pc-windows-gnu','-p','openstreamxr-protocol','-p','openstreamxr-host')
    }
    Invoke-Cargo @('build','--locked','--release','--target','x86_64-pc-windows-gnu','-p','openstreamxr-host')
    New-Item -ItemType Directory -Path $artifactRoot -Force | Out-Null
    $binary = Join-Path $artifactRoot 'openstreamxr-host.exe'
    Copy-Item -LiteralPath (Join-Path $env:CARGO_TARGET_DIR 'x86_64-pc-windows-gnu/release/openstreamxr-host.exe') -Destination $binary
    $info = @{builtAtUtc=[DateTime]::UtcNow.ToString('o');sha256=(Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash.ToLowerInvariant();target='x86_64-pc-windows-gnu';rustc=((& $toolchain.rustcExe --version)-join'');tests=if($SkipTests){'not run'}else{'passed'}}
    $info | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $artifactRoot 'build-info.json') -Encoding utf8
    Write-Output "Windows host ready: $binary"
} finally { Pop-Location }
