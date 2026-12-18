[CmdletBinding()]
param(
    [string]$AdbPath,
    [string]$DeviceSerial,
    [ValidateSet('org.openstreamxr.smoke','org.openstreamxr.desktop')][string]$PackageName = 'org.openstreamxr.desktop',
    [ValidateRange(1, 65535)][int]$HostPort = 28282,
    [ValidateRange(0, 30)][int]$ObserveSeconds = 5,
    [switch]$NoSave
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$projectRoot = Split-Path -Parent $PSScriptRoot
$toolchainPath = Join-Path $projectRoot '.local/toolchain.json'
$tokenForRedaction = ''
$report = [ordered]@{
    checkedAtUtc = [DateTime]::UtcNow.ToString('o')
    status = 'inspecting'
    package = $packageName
    observationSeconds = $ObserveSeconds
    notes = @('Diagnostics only: no install, launch, pairing, tunnel or device-setting changes.')
}

function Protect-SessionText([string]$Text) {
    if ($tokenForRedaction) { $Text = $Text.Replace($tokenForRedaction, '[REDACTED]') }
    return [regex]::Replace($Text, '(?i)\b[0-9a-f]{64}\b', '[REDACTED]')
}

function Measure-LogCounter {
    param([string]$Text, [string]$Pattern, [string]$Meaning, [switch]$VideoSession)
    $lines = @($Text -split '\r?\n')
    if ($VideoSession) {
        # Counters may belong to different sender/decoder generations after reconnect.
        $boundary = -1
        for ($index = 0; $index -lt $lines.Count; $index++) {
            if ($lines[$index] -match 'video_connected|video_disconnected|video_decoder=reset') { $boundary = $index }
        }
        if ($boundary -ge 0) { $lines = @($lines | Select-Object -Skip ($boundary + 1)) }
    }
    $samples = [Collections.Generic.List[object]]::new()
    $year = [DateTime]::UtcNow.Year
    foreach ($line in $lines) {
        $counter = [regex]::Match($line, $Pattern)
        $timestamp = [regex]::Match($line, '^(?<day>\d{2}-\d{2})\s+(?<clock>\d{2}:\d{2}:\d{2}\.\d{3})\s')
        if (-not $counter.Success -or -not $timestamp.Success) { continue }
        $time = [DateTime]::MinValue
        $dateText = "$year-$($timestamp.Groups['day'].Value) $($timestamp.Groups['clock'].Value)"
        if (-not [DateTime]::TryParseExact($dateText, 'yyyy-MM-dd HH:mm:ss.fff', [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::None, [ref]$time)) { continue }
        $value = [UInt64]$counter.Groups['value'].Value
        $generation = if ($counter.Groups['generation'].Success) { $counter.Groups['generation'].Value } else { $null }
        if ($samples.Count -gt 0) {
            $previous = $samples[$samples.Count - 1]
            if ($time -lt $previous.time.AddDays(-180)) { $year++; $time = $time.AddYears(1) }
            if ($value -lt $previous.value -or ($generation -and $previous.generation -ne $generation)) { $samples.Clear() }
        }
        $samples.Add([pscustomobject]@{ time = $time; value = $value; generation = $generation })
    }
    $result = [ordered]@{
        status = 'insufficient_samples'
        meaning = $Meaning
        unit = 'counter increments per second'
        ratePerSecond = $null
        sampleCount = $samples.Count
        logTimestampTimezone = 'device local; no offset in logcat threadtime'
    }
    if ($samples.Count -ge 2) {
        $first = $samples[0]; $last = $samples[$samples.Count - 1]
        $seconds = ($last.time - $first.time).TotalSeconds
        if ($seconds -gt 0) {
            $delta = [decimal]$last.value - [decimal]$first.value
            $result.status = 'measured'
            $result.ratePerSecond = [Math]::Round([double]$delta / $seconds, 3)
            $result.firstCounter = $first.value
            $result.lastCounter = $last.value
            $result.deltaCounter = $delta
            $result.durationSeconds = [Math]::Round($seconds, 3)
            $result.firstLogTime = $first.time.ToString('yyyy-MM-ddTHH:mm:ss.fff')
            $result.lastLogTime = $last.time.ToString('yyyy-MM-ddTHH:mm:ss.fff')
            if ($last.generation) { $result.generation = $last.generation }
        }
    }
    return $result
}

function Get-CounterRates([string]$Text) {
    return [ordered]@{
        videoSourceSequence = Measure-LogCounter -Text $Text -Pattern 'video_received seq=(?<value>\d+)' -Meaning 'Sender sequence progression; gaps can include packets not delivered. This is not a count of received packets or displayed FPS.' -VideoSession
        decoderSurfaceReleases = Measure-LogCounter -Text $Text -Pattern 'video_output count=(?<value>\d+)' -Meaning 'Decoded outputs released for SurfaceTexture rendering; older decoded buffers can be discarded. Not all decoded frames and not headset display FPS.' -VideoSession
        textureLatches = Measure-LogCounter -Text $Text -Pattern 'video_latched count=(?<value>\d+).*generation=(?<generation>\d+)' -Meaning 'New SurfaceTexture timestamps latched by the XR thread. Does not establish that every image was displayed to the user.' -VideoSession
        jpegSourceSequence = Measure-LogCounter -Text $Text -Pattern 'desktop_received seq=(?<value>\d+)' -Meaning 'JPEG sender sequence progression, not a received-frame or displayed-frame counter.'
    }
}

function Get-VideoDetails([string]$Text) {
    $result = [ordered]@{ decoderKnown = $false; decoderMatchesLatestSession = $false; lastConnectionState = 'unknown'; decoder = $null; latestCodecConfig = $null; latestReceived = $null; latestSurfaceOutputCount = $null; latestLatched = $null; quad = [ordered]@{ lastState = 'unknown'; latestCreated = $null; latestCopied = $null; fallback = $null } }
    foreach ($line in ($Text -split '\r?\n')) {
        if ($line -match 'video_connected') { $result.lastConnectionState = 'connected'; $result.decoderMatchesLatestSession = $false }
        if ($line -match 'video_disconnected') { $result.lastConnectionState = 'disconnected'; $result.decoderMatchesLatestSession = $false }
        if ($line -match 'video_decoder=reset') { $result.lastConnectionState = 'decoder_reset'; $result.decoderMatchesLatestSession = $false }
        if ($line -match 'video_config_received codec=(\S+) bytes=(\d+)') {
            $result.latestCodecConfig = [ordered]@{ codec = $Matches[1]; bytes = [int]$Matches[2] }
        }
        if ($line -match 'video_decoder name=(\S+) codec=(\S+) hardware=(true|false) low_latency_feature=(true|false) size_rate_supported=(true|false) size=(\d+)x(\d+) fps=([\d.eE+-]+) output=(\S+)') {
            $result.decoderKnown = $true
            $result.decoderMatchesLatestSession = $true
            $result.lastConnectionState = 'decoder_configured'
            $result.decoder = [ordered]@{ name=$Matches[1]; codec=$Matches[2]; hardware=$Matches[3] -eq 'true'; lowLatencyFeature=$Matches[4] -eq 'true'; sizeRateSupported=$Matches[5] -eq 'true'; width=[int]$Matches[6]; height=[int]$Matches[7]; configuredFrameRate=[double]::Parse($Matches[8], [Globalization.CultureInfo]::InvariantCulture); output=$Matches[9] }
        }
        if ($line -match 'video_received seq=(\d+) bytes=(\d+) size=(\d+)x(\d+) keyframe=(true|false) pts_us=(\d+)') {
            $result.latestReceived = [ordered]@{ sequence=[UInt64]$Matches[1]; bytes=[int]$Matches[2]; width=[int]$Matches[3]; height=[int]$Matches[4]; keyframe=$Matches[5] -eq 'true'; streamPtsUs=[UInt64]$Matches[6] }
        }
        if ($line -match 'video_output count=(\d+)') { $result.latestSurfaceOutputCount = [UInt64]$Matches[1] }
        if ($line -match 'video_latched count=(\d+) decoder_outputs=(\d+) size=(\d+)x(\d+) pts_ns=(\d+) generation=(\d+)') {
            $result.latestLatched = [ordered]@{ count=[UInt64]$Matches[1]; decoderOutputs=[UInt64]$Matches[2]; width=[int]$Matches[3]; height=[int]$Matches[4]; surfaceTimestampNs=[UInt64]$Matches[5]; generation=[UInt64]$Matches[6] }
        }
        if ($line -match 'video_quad=created source=(\d+)x(\d+) images=(\d+) format=(0x[0-9a-fA-F]+)') {
            $result.quad.lastState = 'created'
            $result.quad.latestCreated = [ordered]@{ sourceWidth = [int]$Matches[1]; sourceHeight = [int]$Matches[2]; swapchainImages = [int]$Matches[3]; format = $Matches[4] }
        }
        if ($line -match 'video_quad=cop(?:y|ied) count=(\d+) source=(\d+)x(\d+)') {
            $result.quad.lastState = 'copied'
            $result.quad.latestCopied = [ordered]@{ latchCount = [UInt64]$Matches[1]; sourceWidth = [int]$Matches[2]; sourceHeight = [int]$Matches[3] }
        }
        if ($line -match 'video_quad=(?:unavailable|fallback).*\bfallback=(\S+)') {
            $result.quad.lastState = 'fallback'
            $result.quad.fallback = $Matches[1]
        }
    }
    return $result
}

function Invoke-AdbRead {
    param([string[]]$Arguments, [switch]$WithoutSerial)
    $startInfo = [Diagnostics.ProcessStartInfo]::new()
    $startInfo.FileName = $AdbPath
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    $startInfo.RedirectStandardOutput = $true
    $startInfo.RedirectStandardError = $true
    if (-not $WithoutSerial) {
        $startInfo.ArgumentList.Add('-s')
        $startInfo.ArgumentList.Add($DeviceSerial)
    }
    foreach ($argument in $Arguments) { $startInfo.ArgumentList.Add($argument) }
    $process = [Diagnostics.Process]::new()
    $process.StartInfo = $startInfo
    try {
        $null = $process.Start()
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(15000)) {
            $process.Kill($true)
            $process.WaitForExit()
            throw 'Read-only ADB command timed out.'
        }
        return [pscustomobject]@{
            exitCode = $process.ExitCode
            output = ($stdout.GetAwaiter().GetResult() + $stderr.GetAwaiter().GetResult()).Trim()
        }
    } finally { $process.Dispose() }
}

try {
    $toolchain = if (Test-Path -LiteralPath $toolchainPath) {
        Get-Content -LiteralPath $toolchainPath -Raw | ConvertFrom-Json
    } else { $null }
    if (-not $AdbPath -and $toolchain) { $AdbPath = $toolchain.adbExe }
    if (-not $AdbPath) { $AdbPath = (Get-Command adb -ErrorAction Stop).Source }
    $savedDevice = $null
    if (-not $DeviceSerial -and $toolchain.workRoot) {
        $wifiPath = Join-Path $toolchain.workRoot 'device-wifi.json'
        if (Test-Path -LiteralPath $wifiPath) {
            $savedDevice = (Get-Content -LiteralPath $wifiPath -Raw | ConvertFrom-Json).endpoint
        }
    }
    $deviceList = Invoke-AdbRead -WithoutSerial -Arguments @('devices', '-l')
    if ($deviceList.exitCode -ne 0) { throw 'Cannot list ADB devices.' }
    $readyDevices = @($deviceList.output -split '\r?\n' | ForEach-Object {
        if ($_ -match '^(\S+)\s+device\b') { $Matches[1] }
    })
    if (-not $DeviceSerial -and $savedDevice -and $savedDevice -in $readyDevices) { $DeviceSerial = $savedDevice }
    if (-not $DeviceSerial) {
        if ($readyDevices.Count -ne 1) { throw 'Specify -DeviceSerial or connect one already authorized Quest.' }
        $DeviceSerial = $readyDevices[0]
    }
    if ($DeviceSerial -notin $readyDevices) { throw 'Selected Quest is not currently an authorized, online ADB device.' }
    $report.deviceSerial = $DeviceSerial
    $report.battery = (Invoke-AdbRead -Arguments @('shell', 'dumpsys', 'battery')).output
    $report.reverseTunnels = (Invoke-AdbRead -Arguments @('reverse', '--list')).output

    # Inspect only an explicit allowlist of configuration fields. Never persist the raw JSON.
    $lanMode = Invoke-AdbRead -Arguments @('shell', 'run-as', $packageName, 'test', '-f', 'files/lan-desktop.json')
    $configName = if ($lanMode.exitCode -eq 0) { 'files/lan-desktop.json' } else { 'files/desktop-session.json' }
    $report.profile = if ($lanMode.exitCode -eq 0) { 'LAN relay configured' } else { 'No active LAN profile' }
    if ($lanMode.exitCode -ne 0) { $report.notes += 'A saved ADB configuration may be inactive while the headset tries to connect to a paired PC.' }
    $configRead = Invoke-AdbRead -Arguments @('shell', 'run-as', $packageName, 'cat', $configName)
    $report.deviceConfig = [ordered]@{ readable = $configRead.exitCode -eq 0; validJson = $false }
    if ($configRead.exitCode -eq 0) {
        try {
            $sessionConfig = $configRead.output | ConvertFrom-Json
            $tokenForRedaction = [string]$sessionConfig.tokenHex
            $report.deviceConfig.validJson = $true
            $report.deviceConfig.endpoint = [string]$sessionConfig.endpoint
            $codec = [string]$sessionConfig.codec
            $report.deviceConfig.codec = if ([string]::IsNullOrEmpty($codec)) { 'jpeg' } elseif ($codec -in @('jpeg','h264','hevc','av1')) { $codec.ToLowerInvariant() } else { 'unrecognized' }
            $configuredRate = 0.0
            $report.deviceConfig.frameRate = if ([double]::TryParse([string]$sessionConfig.frameRate, [Globalization.NumberStyles]::Float, [Globalization.CultureInfo]::InvariantCulture, [ref]$configuredRate) -and $configuredRate -ge 1 -and $configuredRate -le 240) { $configuredRate } else { $null }
            $report.deviceConfig.tokenPresent = -not [string]::IsNullOrEmpty($tokenForRedaction)
            $report.deviceConfig.tokenFormatValid = $tokenForRedaction -cmatch '^[0-9a-fA-F]{64}$'
            $report.deviceConfig.controlConfigured = [bool]$sessionConfig.controlEndpoint -and $sessionConfig.controlTokenHex -cmatch '^[0-9a-fA-F]{64}$'
            $report.deviceConfig.gamesConfigured = [bool]$sessionConfig.gameEndpoint -and $sessionConfig.gameTokenHex -cmatch '^[0-9a-fA-F]{64}$'
        } catch {
            $report.notes += 'Device session file could not be parsed; raw content and parse error are omitted.'
        }
    }

    $hostProcesses = @(Get-Process -Name 'openstreamxr-host' -ErrorAction SilentlyContinue)
    $report.hostProcesses = @($hostProcesses | ForEach-Object {
        [ordered]@{ processId = $_.Id; processName = $_.ProcessName }
    })
    $listeners = @(Get-NetTCPConnection -State Listen -LocalPort $HostPort -ErrorAction SilentlyContinue)
    $report.hostPort = $HostPort
    $report.tcpListeners = @($listeners | ForEach-Object {
        [ordered]@{ localAddress = $_.LocalAddress; localPort = $_.LocalPort; owningProcess = $_.OwningProcess }
    })
    $report.hostOwnsListener = @($listeners | Where-Object { $_.OwningProcess -in $hostProcesses.Id }).Count -gt 0
    $report.lanGateway = [ordered]@{
        listening = @(Get-NetTCPConnection -State Listen -LocalPort 28285 -ErrorAction SilentlyContinue | Where-Object { $_.OwningProcess -in $hostProcesses.Id }).Count -gt 0
        receiving = [bool](& (Join-Path $PSScriptRoot 'Manage-LanPairing.ps1') -Action Status).connected
    }

    $appProcess = (Invoke-AdbRead -Arguments @('shell', 'pidof', $packageName)).output
    $report.appProcessId = if ($appProcess -match '^\d+$') { $appProcess } else { $null }
    $filteredLog = ''
    $observedLog = ''
    if ($report.appProcessId) {
        $logArguments = @('--pid', $report.appProcessId, '-v', 'threadtime', '-s', 'OpenStreamXR:I', 'AndroidRuntime:E', 'DEBUG:E', '*:S')
        # Retain startup details before a busy render loop can evict them during observation.
        $initialBuffered = Invoke-AdbRead -Arguments (@('logcat', '-d', '-t', '6000') + $logArguments)
        if ($initialBuffered.exitCode -ne 0) { throw 'Cannot read initial process-scoped logcat.' }
        $logStart = Invoke-AdbRead -Arguments @('shell', "date '+%m-%d %H:%M:%S.000'")
        if ($logStart.exitCode -ne 0) { throw 'Cannot obtain the Quest log timestamp.' }
        if ($ObserveSeconds -gt 0) { Start-Sleep -Seconds $ObserveSeconds }
        $buffered = Invoke-AdbRead -Arguments (@('logcat', '-d', '-t', '6000') + $logArguments)
        $sample = Invoke-AdbRead -Arguments (@('logcat', '-d', '-T', $logStart.output) + $logArguments)
        if ($buffered.exitCode -ne 0 -or $sample.exitCode -ne 0) { throw 'Cannot read process-scoped logcat.' }
        $markerPattern = 'OpenStreamXR|FATAL EXCEPTION|Fatal signal'
        $bufferedLines = @($initialBuffered.output -split '\r?\n') + @($buffered.output -split '\r?\n')
        $filteredLog = Protect-SessionText (($bufferedLines | Where-Object { $_ -match $markerPattern } | Select-Object -Unique) -join "`n")
        $observedLog = Protect-SessionText (($sample.output -split '\r?\n' | Where-Object { $_ -match $markerPattern }) -join "`n")
        $endProcess = (Invoke-AdbRead -Arguments @('shell', 'pidof', $packageName)).output
        $report.sameProcessAfterObservation = $endProcess -eq $appProcess
        $report.bufferedEvidence = [ordered]@{
            lanAuthenticated = $filteredLog -match 'lan_profile=authenticated'
            focused = $filteredLog -match 'FOCUSED'
            validHeadAndRenderedFrames = $filteredLog -match 'rendered=[1-9][0-9]* .*head_valid=true'
            desktopConfigLoaded = $filteredLog -match 'desktop_config=loaded'
            desktopConnected = $filteredLog -match 'desktop_connected'
            desktopUploaded = $filteredLog -match 'desktop_uploaded seq='
            videoConnected = $filteredLog -match 'video_connected'
            videoReceived = $filteredLog -match 'video_received seq='
            videoSurfaceOutput = $filteredLog -match 'video_output count='
            videoTextureLatched = $filteredLog -match 'video_latched count='
            videoQuadCreated = $filteredLog -match 'video_quad=created'
            videoQuadCopied = $filteredLog -match 'video_quad=cop(?:y|ied)\b'
            videoQuadFallback = $filteredLog -match 'video_quad=(?:unavailable|fallback)\b'
            controlAuthenticated = $filteredLog -match 'desktop control authenticated'
        }
        $report.observedEvidence = [ordered]@{
            desktopReceivedMarkers = [regex]::Matches($observedLog, 'desktop_received seq=').Count
            desktopDecodedMarkers = [regex]::Matches($observedLog, 'desktop_decoded seq=').Count
            desktopUploadedMarkers = [regex]::Matches($observedLog, 'desktop_uploaded seq=').Count
            disconnectMarkers = [regex]::Matches($observedLog, 'desktop_disconnected').Count
            videoReceivedMarkers = [regex]::Matches($observedLog, 'video_received seq=').Count
            videoSurfaceOutputMarkers = [regex]::Matches($observedLog, 'video_output count=').Count
            videoTextureLatchedMarkers = [regex]::Matches($observedLog, 'video_latched count=').Count
            videoDisconnectMarkers = [regex]::Matches($observedLog, 'video_disconnected').Count
            videoDecoderResetMarkers = [regex]::Matches($observedLog, 'video_decoder=reset').Count
            videoQuadCreatedMarkers = [regex]::Matches($observedLog, 'video_quad=created').Count
            videoQuadCopiedMarkers = [regex]::Matches($observedLog, 'video_quad=cop(?:y|ied)\b').Count
            videoQuadFallbackMarkers = [regex]::Matches($observedLog, 'video_quad=(?:unavailable|fallback)\b').Count
            fatalError = $observedLog -match 'OpenStreamXR.*Fatal:|FATAL EXCEPTION|Fatal signal'
        }
        $report.video = Get-VideoDetails -Text $filteredLog
        $report.bufferedCounterRates = Get-CounterRates -Text $filteredLog
        $report.observedCounterRates = Get-CounterRates -Text $observedLog
    } else { $report.notes += 'Application is not running; no logcat was collected.' }
    $report.notes += 'Buffered evidence may predate this check. Frame markers are sampled by the client; their count is not FPS.'
    $report.notes += 'An uploaded texture and FOCUSED logs do not replace the user stereo, tracking and visible-desktop check.'
    $report.notes += 'Rates use counter deltas divided by device log-timestamp deltas within the latest session/generation; sparse-marker counts are not FPS. End-to-end latency is not measured.'
    $report.notes += 'Quad copy markers are sampled diagnostics, not FPS. A quad copied latch count is a source latch identifier, not an independent copy counter.'
    $report.status = 'inspected'
} catch {
    $report.status = 'incomplete'
    $report.notes += Protect-SessionText $_.Exception.Message
}

if (-not $NoSave) {
    $stamp = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfffZ')
    $resultRoot = Join-Path $projectRoot "artifacts/test-results/desktop-$stamp"
    New-Item -ItemType Directory -Path $resultRoot -Force | Out-Null
    Protect-SessionText ($report | ConvertTo-Json -Depth 8) |
        Set-Content -LiteralPath (Join-Path $resultRoot 'report.json') -Encoding utf8
    if ($filteredLog) { $filteredLog | Set-Content -LiteralPath (Join-Path $resultRoot 'logcat-buffered.txt') -Encoding utf8 }
    if ($observedLog) { $observedLog | Set-Content -LiteralPath (Join-Path $resultRoot 'logcat-observed.txt') -Encoding utf8 }
    Write-Output "Report: $resultRoot"
}
Protect-SessionText ($report | ConvertTo-Json -Depth 8)
if ($report.status -eq 'incomplete') { exit 2 }
