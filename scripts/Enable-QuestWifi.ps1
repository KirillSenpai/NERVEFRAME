[CmdletBinding()]
param(
    [string]$AdbPath,
    [string]$DeviceSerial,
    [string]$Address
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$projectRoot = Split-Path -Parent $PSScriptRoot
$workspaceRoot = Split-Path -Parent (Split-Path -Parent $projectRoot)
if (-not $AdbPath) {
    $configPath = Join-Path $projectRoot '.local/toolchain.json'
    if (-not (Test-Path -LiteralPath $configPath)) { $configPath = Join-Path $workspaceRoot 'work/toolchains/env.json' }
    $config = Get-Content -LiteralPath $configPath -Raw | ConvertFrom-Json
    $AdbPath = $config.adbExe
}
$workRoot = if ($config -and $config.workRoot) { $config.workRoot } else { Join-Path $workspaceRoot 'work' }
New-Item -ItemType Directory -Path $workRoot -Force | Out-Null
if (-not $Address) {
    $deviceLines = & $AdbPath devices -l
    $readyDevices = @($deviceLines | ForEach-Object {
        if ($_ -match '^(\S+)\s+device\b') { $Matches[1] }
    })
    if (-not $DeviceSerial) {
        if ($readyDevices.Count -ne 1) { throw 'Connect and authorize one Quest over USB, or pass -DeviceSerial.' }
        $DeviceSerial = $readyDevices[0]
    }
    $wifiInfo = & $AdbPath -s $DeviceSerial shell ip -o -4 addr show wlan0
    if ($LASTEXITCODE -ne 0 -or ($wifiInfo -join '') -notmatch '\binet\s+(\d{1,3}(?:\.\d{1,3}){3})/') {
        throw 'Quest Wi-Fi IPv4 address not found. Connect the headset and PC to the same local network.'
    }
    $Address = $Matches[1]
    & $AdbPath -s $DeviceSerial tcpip 5555
    if ($LASTEXITCODE -ne 0) { throw 'Cannot enable wireless ADB; authorize USB debugging in the headset.' }
    Start-Sleep -Seconds 2
}
$parsedAddress = $null
if (-not [Net.IPAddress]::TryParse($Address, [ref]$parsedAddress) -or $parsedAddress.AddressFamily -ne [Net.Sockets.AddressFamily]::InterNetwork) {
    throw 'Pass a numeric IPv4 address of your Quest.'
}
$endpoint = "${Address}:5555"
& $AdbPath connect $endpoint
if ($LASTEXITCODE -ne 0) { throw "Cannot connect to $endpoint" }
$state = & $AdbPath -s $endpoint get-state
if ($LASTEXITCODE -ne 0 -or ($state -join '').Trim() -ne 'device') { throw 'Wireless connection is not authorized/ready.' }
[ordered]@{ address=$Address; endpoint=$endpoint; verifiedAtUtc=[DateTime]::UtcNow.ToString('o') } |
    ConvertTo-Json | Set-Content -LiteralPath (Join-Path $workRoot 'device-wifi.json') -Encoding utf8
Write-Output "Wireless ADB ready: $endpoint. The USB cable can now be unplugged."
Write-Output "Deploy with: ./scripts/Test-Quest.ps1 -DeviceSerial $endpoint -Install -Launch"
