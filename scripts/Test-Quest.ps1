[CmdletBinding()]
param(
    [string]$AdbPath,
    [string]$DeviceSerial,
    [string]$ApkPath,
    [ValidatePattern('^org\.openstreamxr\.(smoke|desktop|pcvr)$')][string]$PackageName = 'org.openstreamxr.desktop',
    [switch]$Install,
    [switch]$Launch,
    [switch]$Observe,
    [ValidateRange(3, 120)][int]$ObserveSeconds = 15
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$projectRoot = Split-Path -Parent $PSScriptRoot
$workspaceRoot = Split-Path -Parent (Split-Path -Parent $projectRoot)
$configPath = Join-Path $projectRoot '.local/toolchain.json'
if (-not (Test-Path -LiteralPath $configPath)) { $configPath = Join-Path $workspaceRoot 'work/toolchains/env.json' }
if (-not $AdbPath -and (Test-Path -LiteralPath $configPath)) { $AdbPath = (Get-Content -LiteralPath $configPath -Raw | ConvertFrom-Json).adbExe }
if (-not $AdbPath) { $AdbPath = (Get-Command adb -ErrorAction Stop).Source }
if (-not $ApkPath) {
    $relativeApk = switch ($PackageName) {
        'org.openstreamxr.smoke'   { 'artifacts/openstreamxr-smoke-arm64-debug.apk' }
        'org.openstreamxr.desktop' {
            [xml]$manifest = Get-Content -LiteralPath (Join-Path $projectRoot 'AndroidManifest.xml') -Raw
            $version = $manifest.manifest.GetAttribute('versionName', 'http://schemas.android.com/apk/res/android')
            if ($version -notmatch '^[0-9A-Za-z.+_-]+$') { throw 'Unexpected NERVEFRAME manifest version.' }
            "artifacts/nerveframe-$version-arm64-debug.apk"
        }
        'org.openstreamxr.pcvr'    { 'artifacts/pcvr/quest-preview/openstreamxr-pcvr-0.1.8-arm64-debug.apk' }
    }
    $ApkPath = Join-Path $projectRoot $relativeApk
}
$timestamp = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfffZ')
$resultRoot = Join-Path $projectRoot "artifacts/test-results/$timestamp"
New-Item -ItemType Directory -Path $resultRoot -Force | Out-Null
$report = [ordered]@{ checkedAtUtc = [DateTime]::UtcNow.ToString('o'); package = $PackageName; status = 'started'; installed = $false; launched = $false; renderingConfirmed = $false; userVisualCheck = 'pending'; notes = @() }

function Invoke-Adb {
    param([string[]]$Arguments, [int]$TimeoutSeconds = 30, [switch]$AllowFailure)
    $startInfo = [Diagnostics.ProcessStartInfo]::new()
    $startInfo.FileName = $AdbPath
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    $startInfo.RedirectStandardOutput = $true
    $startInfo.RedirectStandardError = $true
    foreach ($argument in (@('-s', $DeviceSerial) + $Arguments)) { $startInfo.ArgumentList.Add($argument) }
    $process = [Diagnostics.Process]::new()
    $process.StartInfo = $startInfo
    try {
        $null = $process.Start()
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit($TimeoutSeconds * 1000)) {
            $process.Kill($true)
            $process.WaitForExit()
            throw "ADB command timed out after $TimeoutSeconds seconds: $($Arguments -join ' ')"
        }
        $result = ($stdout.GetAwaiter().GetResult() + $stderr.GetAwaiter().GetResult()).Trim()
        if ($process.ExitCode -ne 0 -and -not $AllowFailure) { throw $result }
        return $result
    } finally {
        $process.Dispose()
    }
}

try {
    $deviceOutput = & $AdbPath devices -l 2>&1
    if ($LASTEXITCODE -ne 0) { throw ($deviceOutput -join "`n") }
    $deviceOutput | Set-Content -LiteralPath (Join-Path $resultRoot 'adb-devices.txt') -Encoding utf8
    $devices = @($deviceOutput | ForEach-Object { if ($_ -match '^(\S+)\s+(device|unauthorized|offline)\b(.*)$') { [pscustomobject]@{serial=$Matches[1]; state=$Matches[2]; details=$Matches[3]} } })
    if (-not $DeviceSerial) {
        $readyDevices = @($devices | Where-Object state -eq 'device')
        if ($readyDevices.Count -ne 1) { throw "Expected one authorized device; found $($readyDevices.Count). Connect/authorize Quest or pass -DeviceSerial." }
        $DeviceSerial = $readyDevices[0].serial
    }
    $report.deviceSerial = $DeviceSerial
    $report.model = Invoke-Adb @('shell','getprop','ro.product.model')
    $report.androidApi = Invoke-Adb @('shell','getprop','ro.build.version.sdk')
    $report.abi = Invoke-Adb @('shell','getprop','ro.product.cpu.abilist')
    $report.battery = Invoke-Adb @('shell','dumpsys','battery')
    if ($Install) {
        if (-not (Test-Path -LiteralPath $ApkPath)) { throw "APK does not exist: $ApkPath" }
        $report.apkSha256 = (Get-FileHash -LiteralPath $ApkPath -Algorithm SHA256).Hash.ToLowerInvariant()
        $report.installOutput = Invoke-Adb -Arguments @('install','-r',$ApkPath) -TimeoutSeconds 90
        $report.installed = $report.installOutput -match '(?m)^Success\s*$'
        if (-not $report.installed) { throw 'ADB install did not report Success' }
    }
    if ($Launch -or $Observe) {
        $deviceLogStart = Invoke-Adb @('shell', "date '+%m-%d %H:%M:%S.000'")
        if ($Launch) {
            $report.launchOutput = Invoke-Adb @('shell','am','start','-W','-n',"$PackageName/android.app.NativeActivity")
            if ($report.launchOutput -match '(?m)^Error:') { throw $report.launchOutput }
            $report.launched = $report.launchOutput -match '(?m)^Status:\s*ok'
        }
        $initialProcessId = Invoke-Adb -Arguments @('shell','pidof',$PackageName) -AllowFailure
        if ($Observe -and -not $Launch -and $initialProcessId -notmatch '^\d+$') {
            throw 'Open the requested app in the headset before observing it.'
        }
        Start-Sleep -Seconds $ObserveSeconds
        $report.appProcessId = Invoke-Adb -Arguments @('shell','pidof',$PackageName) -AllowFailure
        $logArguments = @('logcat','-d','-T',$deviceLogStart,'-v','threadtime')
        if ($initialProcessId -match '^\d+$') { $logArguments += @('--pid',$initialProcessId) }
        $logArguments += @('-s','OpenStreamXR:I','OpenStreamXRPCVR:I','AndroidRuntime:E','OpenXR-Loader:V','DEBUG:E','linker:E','*:S')
        $logText = Invoke-Adb -Arguments $logArguments
        $logText | Set-Content -LiteralPath (Join-Path $resultRoot 'logcat.txt') -Encoding utf8
        $report.desktopRenderingConfirmed = $logText -match 'OpenStreamXR: .*rendered=[1-9][0-9]* state=FOCUSED head_valid=true'
        $report.pcvrRenderingConfirmed = $logText -match 'OpenStreamXRPCVR: .*state=FOCUSED rendered=[1-9][0-9]*'
        $report.renderingConfirmed = switch ($PackageName) {
            'org.openstreamxr.pcvr' { $report.pcvrRenderingConfirmed }
            'org.openstreamxr.desktop' { $report.desktopRenderingConfirmed -or $report.pcvrRenderingConfirmed }
            'org.openstreamxr.smoke' { $logText -match 'OpenStreamXR.*rendered=[1-9][0-9]* .*head_valid=true' }
        }
        if ($PackageName -in @('org.openstreamxr.desktop', 'org.openstreamxr.pcvr')) {
            $stereoSamples = [regex]::Matches($logText, 'OpenStreamXRPCVR.*state=FOCUSED rendered=[1-9][0-9]*.*?unique_stereo=(\d+)')
            $report.pcvrStereoSamples = @($stereoSamples | ForEach-Object { [long]$_.Groups[1].Value })
            $report.pcvrStereoConfirmed = [bool]($report.pcvrStereoSamples | Where-Object { $_ -gt 0 } | Select-Object -First 1)
            $report.pcvrStreamAdvanced = $stereoSamples.Count -ge 2 -and $report.pcvrStereoSamples[-1] -gt $report.pcvrStereoSamples[0]
            $report.pcvrPipelineSamples = @(
                foreach ($line in [regex]::Matches($logText, '(?m)^.*?OpenStreamXRPCVR: PCVR pipeline (?<counters>rev=\d+(?: [a-z_]+=\d+)+)\r?$')) {
                    $sample = [ordered]@{}
                    foreach ($counter in [regex]::Matches($line.Groups['counters'].Value, '(?<name>[a-z_]+)=(?<count>\d+)')) {
                        $sample[$counter.Groups['name'].Value] = [long]$counter.Groups['count'].Value
                    }
                    $sample
                }
            )
        }
        if ($logText -match 'OpenStreamXR.*Fatal:|FATAL EXCEPTION|Fatal signal') {
            throw 'Application reported a fatal error; see logcat.txt'
        }
        if ($report.appProcessId -notmatch '^\d+$') { throw 'Application process exited; see logcat.txt' }
        if ($initialProcessId -match '^\d+$' -and $report.appProcessId -ne $initialProcessId) { throw 'Application process restarted; see logcat.txt' }
        if (-not $report.renderingConfirmed) { throw 'Rendering not confirmed; wear the headset and inspect logcat.txt.' }
        $report.notes += 'Rendering evidence in logs does not verify visual quality, tracking accuracy, or controller feel.'
    }
    $report.status = 'completed'
} catch {
    $report.status = 'incomplete'
    $report.notes += $_.Exception.Message
} finally {
    $report | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $resultRoot 'report.json') -Encoding utf8
    $report | ConvertTo-Json -Depth 6
    Write-Output "Report: $resultRoot"
}
if ($report.status -ne 'completed') { exit 2 }
