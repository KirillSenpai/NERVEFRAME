# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$StagePath,
    [ValidateSet('List', 'Trust', 'PreparePreview', 'ConfigureQuality', 'ConfigureColor', 'ConfigureHands')][string]$Action = 'List',
    [string]$ClientHostname,
    [ValidateSet('Detail', 'Balanced', 'Performance')][string]$RenderPreset,
    [ValidateRange(10, 200)][int]$BitrateMbps,
    [ValidateSet('Automatic', 'Linear')][string]$InputColorMode,
    [ValidateSet('Controller', 'Separate')][string]$HandSkeletonMode
)

$ErrorActionPreference = 'Stop'
$configureRender = $PSBoundParameters.ContainsKey('RenderPreset')
$configureBitrate = $PSBoundParameters.ContainsKey('BitrateMbps')
$configureColor = $PSBoundParameters.ContainsKey('InputColorMode')
$configureHands = $PSBoundParameters.ContainsKey('HandSkeletonMode')
if ($Action -eq 'ConfigureQuality' -and -not ($configureRender -or $configureBitrate)) {
    throw 'ConfigureQuality requires -RenderPreset or -BitrateMbps.'
}
if ($Action -ne 'ConfigureQuality' -and ($configureRender -or $configureBitrate)) {
    throw 'Use -Action ConfigureQuality with rendering or bitrate parameters.'
}
if ($Action -eq 'ConfigureColor' -and -not $configureColor) {
    throw 'ConfigureColor requires -InputColorMode.'
}
if ($Action -ne 'ConfigureColor' -and $configureColor) {
    throw 'Use -Action ConfigureColor with -InputColorMode.'
}
if ($Action -eq 'ConfigureHands' -and -not $configureHands) {
    throw 'ConfigureHands requires -HandSkeletonMode Controller or Separate.'
}
if ($Action -ne 'ConfigureHands' -and $configureHands) {
    throw 'Use -Action ConfigureHands with -HandSkeletonMode.'
}
$loopback = '127.0.0.1'
$driverRelative = 'bin/win64/driver_alvr_server.dll'
$hostnamePattern = '\A[A-Za-z0-9][A-Za-z0-9._-]{0,252}\z'
$stageRoot = (Resolve-Path -LiteralPath $StagePath).Path
$driverPath = Join-Path $stageRoot $driverRelative
$stage = Get-Content -LiteralPath (Join-Path $stageRoot 'stage-info.json') -Raw | ConvertFrom-Json -AsHashtable
if ($stage.managementBind -cne $loopback -or $stage.managementPatchSha256 -cnotmatch '^[0-9a-f]{64}$' -or
    $stage.driverName -cne 'alvr_server' -or $stage.sourceRevision -cne 'a9f6542fa507a841f40ab4f3fcb531427cd02550') {
    throw 'Use the staged OpenStreamXR driver built with local-only management.'
}
foreach ($file in @('driver.vrdrivermanifest', $driverRelative)) {
    $hash = (Get-FileHash -LiteralPath (Join-Path $stageRoot $file) -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($hash -cne $stage.files[$file]) { throw "Staged file failed its SHA-256 check: $file" }
}

function Read-StageSession([string]$Path) {
    # ALVR writes the session in place, so a reader can briefly see incomplete JSON.
    for ($attempt = 0; $attempt -lt 5; $attempt++) {
        try {
            $session = Get-Content -LiteralPath $Path -Raw | ConvertFrom-Json -AsHashtable
            if ($session.client_connections -is [System.Collections.IDictionary]) { return $session }
        } catch [System.ArgumentException], [System.IO.IOException], [System.Management.Automation.ItemNotFoundException] { }
        Start-Sleep -Milliseconds 50
    }
    throw 'The staged driver session is unavailable. Start SteamVR manually with the OpenStreamXR driver active.'
}

function Assert-StageListener([int]$Port, [string]$ExpectedDriver) {
    $listeners = @(Get-NetTCPConnection -State Listen -LocalPort $Port -ErrorAction SilentlyContinue)
    if ($listeners.Count -ne 1 -or $listeners[0].LocalAddress -cne $loopback) {
        throw "Expected exactly one IPv4 loopback listener on port $Port for the staged driver. Check SteamVR and close other ALVR components."
    }

    $owner = Get-Process -Id $listeners[0].OwningProcess
    $modules = @(Get-Process -Id $owner.Id -Module | Where-Object ModuleName -EQ 'driver_alvr_server.dll')
    if ($owner.ProcessName -ine 'vrserver' -or $modules.Count -ne 1 -or $modules[0].FileName -ine $ExpectedDriver) {
        throw "The management listener on port $Port is not owned by SteamVR with the selected staged driver."
    }
}

function Send-StageRequest([int]$Port, [System.Collections.IDictionary]$Payload) {
    # The pinned API requires X-ALVR and acknowledges malformed or unapplied settings only through
    # their resulting session state. Each caller checks that state after the request.
    $handler = [System.Net.Http.HttpClientHandler]::new()
    $handler.UseProxy = $false
    $handler.AllowAutoRedirect = $false
    $client = [System.Net.Http.HttpClient]::new($handler)
    $client.Timeout = [TimeSpan]::FromSeconds(3)
    $uri = "http://${loopback}:$Port/api/dashboard-request"
    $request = [System.Net.Http.HttpRequestMessage]::new([System.Net.Http.HttpMethod]::Post, $uri)
    try {
        $request.Headers.Add('X-ALVR', 'true')
        $json = $Payload | ConvertTo-Json -Depth 10 -Compress
        $request.Content = [System.Net.Http.StringContent]::new($json, [System.Text.Encoding]::UTF8, 'application/json')
        $response = $client.SendAsync($request, [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
        try { [void]$response.EnsureSuccessStatusCode() } finally { $response.Dispose() }
    } finally {
        $request.Dispose()
        $client.Dispose()
    }
}

$sessionPath = Join-Path $stageRoot 'session.json'
$session = Read-StageSession $sessionPath
$connection = $session.session_settings.connection
if ($session.server_version -cne '20.14.1' -or $connection.client_discovery.content.auto_trust_clients -isnot [bool] -or
    $connection.client_discovery.content.auto_trust_clients) {
    throw 'The staged session must use ALVR 20.14.1 with automatic client trust disabled.'
}
$port = 0
if (-not [int]::TryParse([string]$connection.web_server_port, [ref]$port) -or $port -lt 1 -or $port -gt 65535) {
    throw 'Invalid management port in the staged session.'
}
if ($Action -eq 'ConfigureColor' -and
    ($session.session_settings.video.encoder_config.hdr.enable_hdr -isnot [bool] -or
        $session.session_settings.video.encoder_config.hdr.enable_hdr)) {
    throw 'ConfigureColor requires an SDR session with HDR disabled.'
}
if ($Action -eq 'ConfigureHands') {
    $controllers = $session.session_settings.headset.controllers
    $skeleton = $controllers.content.hand_skeleton
    $interaction = $controllers.content.hand_tracking_interaction
    if ($controllers.enabled -isnot [bool] -or -not $controllers.enabled -or
        $skeleton.enabled -isnot [bool] -or -not $skeleton.enabled) {
        throw 'ConfigureHands requires controllers and hand_skeleton enabled. It does not enable them automatically.'
    }
    if ($interaction.enabled -isnot [bool] -or $interaction.enabled) {
        throw 'ConfigureHands requires hand_tracking_interaction disabled; NERVEFRAME sends its own gesture inputs.'
    }
    if ($skeleton.content.steamvr_input_2_0 -isnot [bool]) {
        throw 'The staged session has no valid steamvr_input_2_0 setting.'
    }
}
Assert-StageListener $port $driverPath

if ($Action -eq 'ConfigureHands') {
    $separateTrackers = $HandSkeletonMode -eq 'Separate'
    Send-StageRequest $port @{
        SetValues = @(
            @{
                path = @(@{ Name = 'session_settings' }, @{ Name = 'headset' },
                    @{ Name = 'controllers' }, @{ Name = 'content' }, @{ Name = 'hand_skeleton' },
                    @{ Name = 'content' }, @{ Name = 'steamvr_input_2_0' })
                value = $separateTrackers
            }
        )
    }
    $saved = (Read-StageSession $sessionPath).session_settings.headset.controllers.content.hand_skeleton.content
    if ($saved.steamvr_input_2_0 -isnot [bool] -or $saved.steamvr_input_2_0 -ne $separateTrackers) {
        throw 'The driver did not save the requested hand skeleton mode.'
    }
    Write-Output "Saved hand skeleton mode: $HandSkeletonMode."
    Write-Output 'Restart SteamVR and the game manually to apply the hand skeleton mode.'
    return
}

if ($Action -eq 'ConfigureColor') {
    $forceCorrection = $InputColorMode -eq 'Linear'
    Send-StageRequest $port @{
        SetValues = @(
            @{
                path = @(@{ Name = 'session_settings' }, @{ Name = 'video' },
                    @{ Name = 'encoder_config' }, @{ Name = 'hdr' }, @{ Name = 'force_hdr_srgb_correction' })
                value = $forceCorrection
            }
        )
    }
    $hdr = (Read-StageSession $sessionPath).session_settings.video.encoder_config.hdr
    if ($hdr.force_hdr_srgb_correction -isnot [bool] -or
        $hdr.force_hdr_srgb_correction -ne $forceCorrection) {
        throw 'The driver did not save the requested input color mode.'
    }
    Write-Output "Saved SDR input color mode: $InputColorMode."
    Write-Output 'Reconnect PCVR manually to initialize the driver with this color mode.'
    return
}

if ($Action -eq 'ConfigureQuality') {
    $changes = [System.Collections.Generic.List[object]]::new()
    if ($configureRender) {
        $width = switch ($RenderPreset) {
            'Detail' { 2688 }
            'Balanced' { 2144 }
            'Performance' { 1792 }
        }
        foreach ($setting in @('transcoding_view_resolution', 'emulated_headset_view_resolution')) {
            $basePath = @(@{ Name = 'session_settings' }, @{ Name = 'video' }, @{ Name = $setting })
            $changes.Add(@{ path = $basePath + @{ Name = 'variant' }; value = 'Absolute' })
            $changes.Add(@{ path = $basePath + @(@{ Name = 'Absolute' }, @{ Name = 'width' }); value = $width })
            $changes.Add(@{ path = $basePath + @(@{ Name = 'Absolute' }, @{ Name = 'height' }, @{ Name = 'set' }); value = $false })
        }
    }
    if ($configureBitrate) {
        $basePath = @(@{ Name = 'session_settings' }, @{ Name = 'video' }, @{ Name = 'bitrate' }, @{ Name = 'mode' })
        $changes.Add(@{ path = $basePath + @{ Name = 'variant' }; value = 'ConstantMbps' })
        $changes.Add(@{ path = $basePath + @{ Name = 'ConstantMbps' }; value = $BitrateMbps })
    }
    Send-StageRequest $port @{ SetValues = $changes.ToArray() }
    $video = (Read-StageSession $sessionPath).session_settings.video
    if ($configureRender) {
        foreach ($setting in @('transcoding_view_resolution', 'emulated_headset_view_resolution')) {
            $resolution = $video[$setting]
            if ($resolution.variant -cne 'Absolute' -or $resolution.Absolute.width -ne $width -or
                $resolution.Absolute.height.set -isnot [bool] -or $resolution.Absolute.height.set) {
                throw 'The driver did not save the requested render resolution.'
            }
        }
        Write-Output "Saved $RenderPreset render and stream targets: $width pixels per eye in width, automatic height."
        Write-Output 'Restart the game and SteamVR manually to apply the render targets.'
    }
    if ($configureBitrate) {
        if ($video.bitrate.mode.variant -cne 'ConstantMbps' -or
            $video.bitrate.mode.ConstantMbps -ne $BitrateMbps) {
            throw 'The driver did not save the requested constant bitrate.'
        }
        Write-Output "Saved constant video bitrate: $BitrateMbps Mbps. The running stream updates it in about one second."
    }
    return
}

if ($Action -eq 'PreparePreview') {
    Send-StageRequest $port @{
        SetValues = @(
            @{ path = @(@{ Name = 'session_settings' }, @{ Name = 'video' }, @{ Name = 'preferred_codec' }, @{ Name = 'variant' }); value = 'AV1' }
            @{ path = @(@{ Name = 'session_settings' }, @{ Name = 'video' }, @{ Name = 'preferred_fps' }); value = 72 }
        )
    }
    $video = (Read-StageSession $sessionPath).session_settings.video
    if ($video.preferred_codec.variant -cne 'AV1' -or $video.preferred_fps -ne 72) {
        throw 'The driver did not save the requested AV1 and 72 Hz settings.'
    }
    Write-Output 'Saved preview preferences: AV1 and 72 Hz.'
    return
}

$pending = @($session.client_connections.GetEnumerator() | Where-Object {
    $_.Key -cmatch $hostnamePattern -and $_.Value.trusted -is [bool] -and -not $_.Value.trusted -and
    $_.Value.manual_ips -is [System.Collections.IList] -and $_.Value.manual_ips.Count -eq 0 -and
    $_.Value.connection_state -ceq 'Disconnected'
})
if ($Action -eq 'List') {
    if ($pending.Count -eq 0) { Write-Host 'No pending Quest. Enter PCVR in NERVEFRAME and list again.' }
    $pending.Key | Sort-Object -CaseSensitive
    return
}

if ($ClientHostname -cnotmatch $hostnamePattern -or $pending.Key -cnotcontains $ClientHostname) {
    throw 'Specify one exact pending hostname from the List action.'
}
Send-StageRequest $port @{ UpdateClientList = @{ hostname = $ClientHostname; action = 'Trust' } }
$updated = (Read-StageSession $sessionPath).client_connections
if ($updated[$ClientHostname].trusted -ne $true) { throw 'The driver did not save trust for the selected client.' }
Write-Output "Trusted client $ClientHostname."
