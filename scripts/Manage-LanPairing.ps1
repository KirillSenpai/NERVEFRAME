# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
[CmdletBinding()]
param([ValidateSet('Open','Close','Revoke','Status')][string]$Action = 'Status')
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$sessionPath = Join-Path $root '.local/desktop-host.json'
$directory = Join-Path $root '.local/lan'
$gate = Join-Path $directory 'gate.json'
$trust = Join-Path $directory 'trusted.key'
$running = $false
if (Test-Path -LiteralPath $sessionPath) {
    $metadata = Get-Content -LiteralPath $sessionPath -Raw | ConvertFrom-Json
    if ($metadata.transport -eq 'lan' -and $metadata.status -eq 'running') {
        $process = Get-Process -Id $metadata.processId -ErrorAction SilentlyContinue
        $running = $null -ne $process -and $process.Path -eq (Join-Path $root 'artifacts/windows-host/openstreamxr-host.exe') -and
            $process.StartTime.ToUniversalTime().Ticks -eq ([datetime]$metadata.processStartedAtUtc).ToUniversalTime().Ticks
    }
}
if ($Action -eq 'Open' -and -not $running) { throw 'Start NERVEFRAME Host in LAN mode first.' }
if ($Action -ne 'Status') {
    $null = New-Item -Path $directory -ItemType Directory -Force
    $guard = [IO.File]::Open((Join-Path $directory 'pair.lock'), 'OpenOrCreate', 'ReadWrite', 'ReadWrite')
    try {
        $guard.Lock(0,1)
        if ($Action -eq 'Open') {
            $rng = [Security.Cryptography.RandomNumberGenerator]
            $expires = [DateTimeOffset]::UtcNow.AddMinutes(2)
            $data = @{
                code=$rng::GetInt32(100000000).ToString('D8',[Globalization.CultureInfo]::InvariantCulture)
                serial=[Convert]::ToHexString($rng::GetBytes(16))
                until=$expires.ToUnixTimeSeconds()
            }
            [IO.File]::WriteAllText("$gate.tmp", ($data | ConvertTo-Json -Compress))
            [IO.File]::Move("$gate.tmp",$gate,$true)
        } else {
            [IO.File]::Delete($gate)
            if ($Action -eq 'Revoke') { [IO.File]::Delete($trust) }
        }
    } finally { $guard.Dispose() }
}
$result = [ordered]@{
    computer=[Environment]::MachineName
    code=$null
    expiresUtc=$null
    trusted=[IO.File]::Exists($trust)
    connected=$running -and [IO.File]::Exists((Join-Path $directory 'connected'))
}
if ($running -and [IO.File]::Exists($gate)) {
    try {
        $window = [IO.File]::ReadAllText($gate) | ConvertFrom-Json
        $expiry = [DateTimeOffset]::FromUnixTimeSeconds($window.until)
        if ($expiry -gt [DateTimeOffset]::UtcNow) {
            $result.code=$window.code
            $result.expiresUtc=$expiry.UtcDateTime.ToString('o')
        }
    } catch [IO.FileNotFoundException] {
        # The gateway consumed the one-time code while the UI was refreshing.
    }
}
[pscustomobject]$result
