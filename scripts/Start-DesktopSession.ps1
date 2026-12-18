[CmdletBinding()]
param(
    [string]$DeviceSerial,
    [ValidateRange(1024,65535)][int]$Port = 28282,
    [ValidateRange(320,2560)][int]$Width = 1280,
    [ValidateRange(240,1440)][int]$Height = 720,
    [ValidateSet('av1','hevc','h264','jpeg')][string]$Codec = 'av1',
    [ValidateRange(0,60)][int]$Fps = 0,
    [ValidateRange(1000000,200000000)][int]$Bitrate = 40000000,
    [ValidateRange(1,100)][int]$Quality = 80,
    [ValidateRange(0,86400)][int]$DurationSeconds = 1800,
    [switch]$Lan,
    [ipaddress]$LanAddress,
    [switch]$Control,
    [ValidateRange(1024,65535)][int]$ControlPort = 28283,
    [switch]$GameLaunch,
    [ValidateRange(1024,65535)][int]$GamePort = 28284,
    [switch]$Resume
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$projectRoot = Split-Path -Parent $PSScriptRoot
$localRoot = Join-Path $projectRoot '.local'
if ($DurationSeconds -gt 0 -and $DurationSeconds -lt 10) { throw 'Duration must be zero or at least ten seconds.' }
if ($Lan -and $Codec -eq 'jpeg') { throw 'Choose AV1, HEVC or H.264 for LAN.' }
if ($Lan -and -not $PSBoundParameters.ContainsKey('DurationSeconds')) { $DurationSeconds = 0 }
if (-not $Lan) {
    $toolchain = Get-Content -LiteralPath (Join-Path $localRoot 'toolchain.json') -Raw | ConvertFrom-Json
    $adbPath = $toolchain.adbExe
}
if (-not $Lan -and -not $DeviceSerial) {
    $readyDevices = @(& $adbPath devices | ForEach-Object { if ($_ -match '^(\S+)\s+device\s*$') { $Matches[1] } })
    $wifiPath = Join-Path $toolchain.workRoot 'device-wifi.json'
    if ($readyDevices.Count -eq 1) { $DeviceSerial = $readyDevices[0] }
    elseif (Test-Path -LiteralPath $wifiPath) {
        $savedDevice = (Get-Content -LiteralPath $wifiPath -Raw | ConvertFrom-Json).endpoint
        if ($savedDevice -in $readyDevices) { $DeviceSerial = $savedDevice }
    }
}
if (-not $Lan -and -not $DeviceSerial) { throw 'Pass -DeviceSerial for an authorized Quest.' }
$hostExe = Join-Path $projectRoot 'artifacts/windows-host/openstreamxr-host.exe'
if (-not (Test-Path -LiteralPath $hostExe)) { throw 'Build the Windows host first: ./scripts/Build-Host.ps1' }
$sessionMetadata = Join-Path $localRoot 'desktop-host.json'
$packageName = 'org.openstreamxr.desktop'
if (Test-Path -LiteralPath $sessionMetadata) {
    $previous = Get-Content -LiteralPath $sessionMetadata -Raw | ConvertFrom-Json
    $oldProcess = Get-Process -Id $previous.processId -ErrorAction SilentlyContinue
    if ($oldProcess -and $oldProcess.Path -eq $hostExe) { throw 'A session host is already running. Use Stop-DesktopSession.ps1 first.' }
}
function Invoke-Device {
    param([string[]]$Arguments, [string]$StdinText)
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $adbPath
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    if ($null -ne $StdinText) { $start.RedirectStandardInput = $true; $start.StandardInputEncoding = [Text.UTF8Encoding]::new($false) }
    foreach($arg in (@('-s',$DeviceSerial)+$Arguments)) { $start.ArgumentList.Add($arg) }
    $process=[Diagnostics.Process]::new();$process.StartInfo=$start
    try {
        $null=$process.Start()
        $stdout=$process.StandardOutput.ReadToEndAsync();$stderr=$process.StandardError.ReadToEndAsync()
        if($start.RedirectStandardInput){$process.StandardInput.Write($StdinText);$process.StandardInput.Close()}
        if(-not $process.WaitForExit(30000)){$process.Kill($true);throw 'ADB command timed out'}
        $output=($stdout.GetAwaiter().GetResult()+$stderr.GetAwaiter().GetResult()).Trim()
        if($process.ExitCode-ne0){throw $output}
        return $output
    } finally {$process.Dispose()}
}
if ($Lan) {
    $unified = $true
    $lanRoot = Join-Path $localRoot 'lan'
    $null = New-Item -ItemType Directory -Path $lanRoot -Force
    $settingsPath = Join-Path $lanRoot 'host.json'
    $lanId = if (Test-Path -LiteralPath $settingsPath) {
        (Get-Content -LiteralPath $settingsPath -Raw | ConvertFrom-Json).id
    } else { [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(8)) }
    if ($lanId -notmatch '^[a-fA-F0-9]{16}$') { throw 'Invalid stored LAN identity.' }
    $adapters = @(Get-NetAdapter -Physical | Where-Object Status -EQ 'Up' | Select-Object -ExpandProperty ifIndex)
    $candidates = @(Get-NetIPAddress -AddressFamily IPv4 -AddressState Preferred | Where-Object {
        $_.IPAddress -match '^(10\.|192\.168\.|172\.(1[6-9]|2[0-9]|3[01])\.)' -and
        $_.PrefixLength -ge 8 -and $_.PrefixLength -le 30 -and
        ( ($LanAddress -and $_.IPAddress -eq $LanAddress.IPAddressToString) -or
          (-not $LanAddress -and $_.InterfaceIndex -in $adapters) )
    })
    if ($candidates.Count -ne 1) { throw 'Choose one private IPv4 address with -LanAddress.' }
    $hostSettings = @{id=$lanId;ip=$candidates[0].IPAddress;prefix=[int]$candidates[0].PrefixLength;computer=[Environment]::MachineName}
    [IO.File]::WriteAllText($settingsPath, ($hostSettings | ConvertTo-Json -Compress))
    foreach ($stale in 'gate.json','connected') {
        [IO.File]::Delete((Join-Path $lanRoot $stale))
    }
} else {
if ((Invoke-Device @('get-state')) -ne 'device') { throw 'Quest is not authorized/connected.' }
$installedPackage = Invoke-Device @('shell', 'dumpsys', 'package', $packageName)
if ($installedPackage -notmatch '(?m)^\s*versionCode=(\d+)\b') {
    throw 'Install NERVEFRAME on the selected Quest before starting the desktop session.'
}
# The desktop package acquired an in-app PCVR mode in 0.6.0 (versionCode 9).
$unified = [long]$Matches[1] -ge 9
}
$pcvrPackage = if ($unified) { $packageName } else { 'org.openstreamxr.pcvr' }
$sessionPath = Join-Path $localRoot 'desktop-preview-session.json'
if ($Lan) { $sessionPath = Join-Path $lanRoot 'session.json' }
if($Resume){
    if(-not(Test-Path -LiteralPath $sessionPath)){throw 'No existing session credentials to resume.'}
    $session=Get-Content -LiteralPath $sessionPath -Raw | ConvertFrom-Json
    if($session.endpoint-ne"127.0.0.1:$Port" -or $session.tokenHex -notmatch '^[0-9a-fA-F]{64}$'){throw 'Existing session configuration does not match this port.'}
    $savedCodec=if($session.codec){[string]$session.codec}else{'jpeg'}
    $savedFps=if($session.frameRate){[int]$session.frameRate}else{15}
    if($PSBoundParameters.ContainsKey('Codec') -and $Codec-ne$savedCodec){throw 'Resume must use the existing codec; start a new session to change it.'}
    if($Fps-ne0 -and $Fps-ne$savedFps){throw 'Resume must use the existing frame rate.'}
    $Codec=$savedCodec
    $Fps=$savedFps
    if ($session.controlEndpoint) {
        $savedControlPort = ([Net.IPEndPoint]::Parse([string]$session.controlEndpoint)).Port
        if ($PSBoundParameters.ContainsKey('ControlPort') -and $ControlPort -ne $savedControlPort) { throw 'Resume must use the existing control port.' }
        $Control = $true
        $ControlPort = $savedControlPort
    } elseif ($Control) { throw 'Start a new session to enable desktop control.' }
    if ($session.gameEndpoint -or $session.gameTokenHex -or $session.gameReadyTokenHex) {
        $savedGameEndpoint = $null
        if (-not [Net.IPEndPoint]::TryParse([string]$session.gameEndpoint, [ref]$savedGameEndpoint) -or
            $savedGameEndpoint.Address -ne [Net.IPAddress]::Loopback -or $savedGameEndpoint.Port -lt 1024 -or
            $session.gameTokenHex -notmatch '^[0-9a-fA-F]{64}$') { throw 'Invalid saved game launch configuration.' }
        if ($session.gameReadyTokenHex -notmatch '^[0-9a-fA-F]{64}$' -or
            $session.gameReadyTokenHex -in @($session.tokenHex, $session.controlTokenHex, $session.gameTokenHex)) {
            throw 'Saved game launch needs a separate PCVR readiness token. Start a new session with ./scripts/Start-DesktopSession.ps1 -Control -GameLaunch.'
        }
        if ($PSBoundParameters.ContainsKey('GamePort') -and $GamePort -ne $savedGameEndpoint.Port) { throw 'Resume must use the existing game port.' }
        $GameLaunch = $true
        $GamePort = $savedGameEndpoint.Port
    } elseif ($GameLaunch) { throw 'Start a new session to enable game launch.' }
}else{
    if($Fps-eq0){$Fps=if($Codec-ne'jpeg'){60}else{15}}
    $tokenBytes = [byte[]]::new(32)
    [Security.Cryptography.RandomNumberGenerator]::Fill($tokenBytes)
    $session = [ordered]@{endpoint="127.0.0.1:$Port";tokenHex=[Convert]::ToHexString($tokenBytes).ToLowerInvariant();codec=$Codec;frameRate=$Fps}
    if ($Control) {
        [Security.Cryptography.RandomNumberGenerator]::Fill($tokenBytes)
        $session.controlEndpoint = "127.0.0.1:$ControlPort"
        $session.controlTokenHex = [Convert]::ToHexString($tokenBytes).ToLowerInvariant()
    }
    if ($GameLaunch) {
        [Security.Cryptography.RandomNumberGenerator]::Fill($tokenBytes)
        $session.gameEndpoint = "127.0.0.1:$GamePort"
        $session.gameTokenHex = [Convert]::ToHexString($tokenBytes).ToLowerInvariant()
        [Security.Cryptography.RandomNumberGenerator]::Fill($tokenBytes)
        $session.gameReadyTokenHex = [Convert]::ToHexString($tokenBytes).ToLowerInvariant()
    }
}
if ($Control -and ($ControlPort -eq $Port -or $Codec -eq 'jpeg')) { throw 'Desktop control needs a separate port and hardware video.' }
if ($GameLaunch -and ($GamePort -eq $Port -or ($Control -and $GamePort -eq $ControlPort) -or $Codec -eq 'jpeg')) {
    throw 'Game launch needs a separate port and hardware video.'
}
if ($Lan) {
    if (-not $Resume) { [IO.File]::WriteAllText($sessionPath,($session | ConvertTo-Json -Compress)) }
} else {
if ($GameLaunch) {
    $pcvrGameJson = [ordered]@{gameEndpoint=$session.gameEndpoint;gameTokenHex=$session.gameReadyTokenHex} | ConvertTo-Json -Compress
    $null = Invoke-Device @('shell','run-as',$pcvrPackage,'mkdir','-p','files')
    $null = Invoke-Device -Arguments @('shell',"run-as $pcvrPackage sh -c 'cat > files/game-launch.json.tmp && mv files/game-launch.json.tmp files/game-launch.json'") -StdinText $pcvrGameJson
}
if (-not $Resume) {
    if (-not ($GameLaunch -and $unified)) {
        $null = Invoke-Device @('shell','run-as',$packageName,'mkdir','-p','files')
    }
    if ($unified -and -not $GameLaunch) {
        $null = Invoke-Device @('shell','run-as',$packageName,'rm','-f','files/game-launch.json')
    }
    $sessionJson = $session | ConvertTo-Json -Compress
    $desktopJson = $sessionJson
    if ($GameLaunch) {
        $desktopConfig = @{} + $session
        $desktopConfig.Remove('gameReadyTokenHex')
        $desktopJson = $desktopConfig | ConvertTo-Json -Compress
    }
    $null = Invoke-Device -Arguments @('shell',"run-as $packageName sh -c 'cat > files/desktop-session.json.tmp && mv files/desktop-session.json.tmp files/desktop-session.json'") -StdinText $desktopJson
    [IO.File]::WriteAllText($sessionPath,$sessionJson,[Text.UTF8Encoding]::new($false))
}
}
$stamp = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfffZ')
$stdoutPath = Join-Path $localRoot "desktop-host-$stamp.stdout.log"
$stderrPath = Join-Path $localRoot "desktop-host-$stamp.stderr.log"
$stopFile = Join-Path $localRoot "desktop-host-$stamp.stop"
$hostArguments=@('--config',('"{0}"' -f $sessionPath),'--bind',"127.0.0.1:$Port",'--codec',$Codec,'--width',"$Width",'--height',"$Height",'--fps',"$Fps",'--quality',"$Quality",'--stop-file',('"{0}"' -f $stopFile))
if ($DurationSeconds) { $hostArguments+=@('--duration',"$DurationSeconds") }
if ($Lan) { $hostArguments+=@('--lan-dir',('"{0}"' -f $lanRoot)) }
if ($Control) { $hostArguments += @('--control-port',"$ControlPort") }
if ($GameLaunch) { $hostArguments += @('--game-port',"$GamePort") }
if($Codec-ne'jpeg'){
    $mediaConfig=Join-Path $localRoot 'media-tools.json'
    if (Test-Path -LiteralPath $mediaConfig) {
        $media = Get-Content -LiteralPath $mediaConfig -Raw | ConvertFrom-Json
        $mediaExe = [string]$media.ffmpegExe
    } else {
        $mediaExe = Join-Path $projectRoot 'media/bin/ffmpeg.exe'
    }
    if (-not [IO.Path]::IsPathFullyQualified($mediaExe) -or -not [IO.File]::Exists($mediaExe) -or
        [IO.Path]::GetFileName($mediaExe) -ne 'ffmpeg.exe') { throw 'Configured FFmpeg executable is missing.' }
    $mediaDir = [IO.Path]::GetDirectoryName($mediaExe)
    $manifestPath = Join-Path $projectRoot 'third_party/ffmpeg/provenance.json'
    $downloadPin = Join-Path $projectRoot 'third_party/ffmpeg/windows-lgpl-download.json'
    if (-not [IO.File]::Exists($mediaConfig) -and [IO.File]::Exists($downloadPin)) {
        $manifestPath = $downloadPin
    }
    if (-not [IO.File]::Exists($manifestPath)) { throw 'FFmpeg provenance is missing.' }
    $pin = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json -AsHashtable
    $expectedMedia = $pin.sharedBinaryHashes
    if ($expectedMedia -isnot [Collections.IDictionary] -or $expectedMedia.Count -ne 7 -or
        @($expectedMedia.Keys | Where-Object { $_ -cnotmatch '^[a-z0-9]+-[0-9]+\.dll$' }).Count) {
        throw 'Unexpected FFmpeg shared library list.'
    }
    foreach ($dll in [IO.Directory]::EnumerateFiles($mediaDir, '*.dll')) {
        if (-not $expectedMedia.Contains([IO.Path]::GetFileName($dll))) { throw 'Unrecognized FFmpeg library.' }
    }
    $expectedMedia['ffmpeg.exe'] = $pin.executableSha256
    foreach ($item in $expectedMedia.GetEnumerator()) {
        $file = Join-Path $mediaDir $item.Key
        if ($item.Value -cnotmatch '^[a-f0-9]{64}$' -or -not [IO.File]::Exists($file) -or
            (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $item.Value) {
            throw ('FFmpeg file verification failed — ' + $item.Key)
        }
    }
    $hostArguments+=@('--ffmpeg',('"{0}"' -f $mediaExe),'--bitrate',"$Bitrate")
}
$hostProcess = $null
$metadata = $null
$tunnels = @()
$requestedPorts = @($Port)
if ($Control) { $requestedPorts += $ControlPort }
if ($GameLaunch) { $requestedPorts += $GamePort }
if ($Lan) { $requestedPorts = @() }
try {
    foreach ($tunnelPort in $requestedPorts) {
        $null = Invoke-Device @('reverse',"tcp:$tunnelPort","tcp:$tunnelPort")
        $tunnels += $tunnelPort
    }
    $hostProcess = Start-Process -FilePath $hostExe -ArgumentList $hostArguments -PassThru -WindowStyle Hidden -RedirectStandardOutput $stdoutPath -RedirectStandardError $stderrPath -WorkingDirectory $projectRoot
    $metadata=[ordered]@{processId=$hostProcess.Id;startedAtUtc=[DateTime]::UtcNow.ToString('o');processStartedAtUtc=$hostProcess.StartTime.ToUniversalTime().ToString('o');executable=$hostExe;deviceSerial=$DeviceSerial;package=$packageName;sessionPath=$sessionPath;port=$Port;controlPort=$(if ($Control) { $ControlPort } else { $null });stopFile=$stopFile;codec=$Codec;frameRate=$Fps;bitrate=$Bitrate;transport='ADB reverse over existing device connection';stdoutPath=$stdoutPath;stderrPath=$stderrPath;durationSeconds=$DurationSeconds;status='starting'}
    if ($Lan) { $metadata.transport='lan' }
    if ($GameLaunch) { $metadata.gamePort = $GamePort }
    $metadata | ConvertTo-Json | Set-Content -LiteralPath $sessionMetadata -Encoding utf8
    Start-Sleep -Milliseconds 700
    if ($hostProcess.HasExited) { throw "Host exited; inspect $stderrPath" }
    $metadata.status='running'
    $metadata | ConvertTo-Json | Set-Content -LiteralPath $sessionMetadata -Encoding utf8
} catch {
    if ($hostProcess -and -not $hostProcess.HasExited) {
        [IO.File]::WriteAllText($stopFile, 'stop')
        $null=$hostProcess.WaitForExit(5000)
    }
    foreach ($tunnelPort in $tunnels) { $null = & $adbPath -s $DeviceSerial reverse --remove "tcp:$tunnelPort" 2>$null }
    if ($metadata) {
        $metadata.status='failed'
        $metadata | ConvertTo-Json | Set-Content -LiteralPath $sessionMetadata -Encoding utf8
    }
    throw
}
if($Codec-ne'jpeg'){Write-Output "$($Codec.ToUpperInvariant()) session started: native primary monitor size, requested $Fps FPS and $Bitrate bps; DXGI/NVENC requested."}
else{Write-Output "JPEG session started: maximum ${Width}x${Height}, up to $Fps FPS, quality $Quality; source aspect ratio preserved."}
if ($Lan) {
    Write-Output 'NERVEFRAME LAN is ready. Use the Host pairing button to authorize a headset.'
    return
}
Write-Output 'Transport: ADB tunnel over the existing Quest connection. Host listens on loopback.'
if ($Control) { Write-Output 'Desktop control enabled on the separate loopback tunnel.' }
if ($GameLaunch) { Write-Output 'Game launch enabled on its own loopback tunnel.' }
if (-not $Resume) {
    $appLabel = if ($unified) { 'NERVEFRAME' } else { 'NERVEFRAME Desktop' }
    Write-Output "Open $appLabel manually in Quest. Reopen it if an older session was active."
}
Write-Output "Session runs for up to $DurationSeconds seconds. Stop: ./scripts/Stop-DesktopSession.ps1"
