# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
# Isolated orchestration tests. Only the listener and HTTP transport are replaced;
# the real parameter checks, fixture hashes, payload and readback still execute.
$ErrorActionPreference = 'Stop'
$sourcePath = Join-Path $PSScriptRoot 'Manage-PcvrClients.ps1'
$source = Get-Content -LiteralPath $sourcePath -Raw
$tokens = $null
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseInput($source, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw $errors[0] }
$functions = @($ast.FindAll({ param($node)
    $node -is [Management.Automation.Language.FunctionDefinitionAst] -and
    $node.Name -in @('Assert-StageListener', 'Send-StageRequest')
}, $false))
if ($functions.Count -ne 2) { throw 'Transport isolation points changed.' }
$mockTransport = @'
function Send-StageRequest([int]$Port, [System.Collections.IDictionary]$Payload) {
    $Payload | ConvertTo-Json -Depth 16 | Set-Content -LiteralPath (Join-Path $stageRoot 'request.json')
    if (Test-Path -LiteralPath (Join-Path $stageRoot 'ignore-request')) { return }
    $saved = Read-StageSession $sessionPath
    foreach ($change in $Payload.SetValues) {
        $target = $saved
        for ($index = 0; $index -lt $change.path.Count - 1; $index++) {
            $target = $target[$change.path[$index].Name]
        }
        $target[$change.path[-1].Name] = $change.value
    }
    $saved | ConvertTo-Json -Depth 32 | Set-Content -LiteralPath $sessionPath
}
'@
foreach ($function in ($functions | Sort-Object { $_.Extent.StartOffset } -Descending)) {
    $replacement = if ($function.Name -eq 'Send-StageRequest') { $mockTransport } else {
        'function Assert-StageListener([int]$Port, [string]$ExpectedDriver) {}'
    }
    $source = $source.Remove($function.Extent.StartOffset, $function.Extent.EndOffset - $function.Extent.StartOffset).
        Insert($function.Extent.StartOffset, $replacement)
}
$scriptUnderTest = [ScriptBlock]::Create($source)
$fixtureRoot = Join-Path ([IO.Path]::GetTempPath()) ('nerveframe-hand-settings-' + [Guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $fixtureRoot
$passed = 0

function Test-Case([string]$Name, [hashtable]$Arguments, [scriptblock]$Arrange, [bool]$ExpectFailure = $false, [bool]$ExpectRequest = $false) {
    $fixture = Join-Path $fixtureRoot $Name
    $null = New-Item -ItemType Directory -Path (Join-Path $fixture 'bin/win64')
    $files = @{}
    foreach ($relative in @('driver.vrdrivermanifest', 'bin/win64/driver_alvr_server.dll')) {
        $filePath = Join-Path $fixture $relative
        'test-fixture' | Set-Content -LiteralPath $filePath
        $files[$relative] = (Get-FileHash -LiteralPath $filePath -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    @{
        managementBind = '127.0.0.1'; managementPatchSha256 = ('0' * 64); driverName = 'alvr_server'
        sourceRevision = 'a9f6542fa507a841f40ab4f3fcb531427cd02550'; files = $files
    } | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $fixture 'stage-info.json')
    $session = @{
        server_version = '20.14.1'; client_connections = @{}
        session_settings = @{
            connection = @{ client_discovery = @{ content = @{ auto_trust_clients = $false } }; web_server_port = 8082 }
            video = @{ preferred_codec = @{variant = 'AV1'}; preferred_fps = 72
                bitrate = @{ mode = @{ variant = 'ConstantMbps'; ConstantMbps = 80 } }
                transcoding_view_resolution = @{ variant = 'Absolute'; Absolute = @{ width = 2144 } }
                encoder_config = @{ hdr = @{ enable_hdr = $false; force_hdr_srgb_correction = $true } }
            }
            headset = @{ controllers = @{ enabled = $true; content = @{
                tracked = $true; emulation_mode = @{ variant = 'Quest2Touch' }
                hand_skeleton = @{ enabled = $true; content = @{ steamvr_input_2_0 = $true; predict = $false } }
                hand_tracking_interaction = @{ enabled = $false }
            } } }
        }
        openvr_config = @{ use_separate_hand_trackers = $true; force_hdr_srgb_correction = $true }
    }
    if ($Arrange) { & $Arrange $session $fixture }
    $sessionFile = Join-Path $fixture 'session.json'
    $session | ConvertTo-Json -Depth 32 | Set-Content -LiteralPath $sessionFile
    $before = Get-Content -LiteralPath $sessionFile -Raw | ConvertFrom-Json -AsHashtable
    $failure = $null
    try { $null = & $scriptUnderTest -StagePath $fixture @Arguments } catch { $failure = $_ }
    if ([bool]$failure -ne $ExpectFailure) { throw "${Name}: unexpected result: $failure" }
    $requestFile = Join-Path $fixture 'request.json'
    if ((Test-Path -LiteralPath $requestFile) -ne $ExpectRequest) { throw "${Name}: unexpected request" }
    $after = Get-Content -LiteralPath $sessionFile -Raw | ConvertFrom-Json -AsHashtable
    if ($ExpectRequest) {
        $request = Get-Content -LiteralPath $requestFile -Raw | ConvertFrom-Json
        $expectedPath = 'session_settings.headset.controllers.content.hand_skeleton.content.steamvr_input_2_0'
        if ($request.SetValues.Count -ne 1 -or ($request.SetValues[0].path.Name -join '.') -cne $expectedPath -or
            $request.SetValues[0].value -isnot [bool] -or
            $request.SetValues[0].value -ne ($Arguments.HandSkeletonMode -eq 'Separate')) {
            throw "${Name}: unexpected payload"
        }
    }
    if (-not $ExpectFailure) {
        $actual = $after.session_settings.headset.controllers.content.hand_skeleton.content.steamvr_input_2_0
        if ($actual -ne ($Arguments.HandSkeletonMode -eq 'Separate')) { throw "${Name}: readback mismatch" }
        # Compare the entire session after undoing the one allowed change.
        $after.session_settings.headset.controllers.content.hand_skeleton.content.steamvr_input_2_0 =
            $before.session_settings.headset.controllers.content.hand_skeleton.content.steamvr_input_2_0
    }
    if (($before | ConvertTo-Json -Depth 32 -Compress) -cne ($after | ConvertTo-Json -Depth 32 -Compress)) {
        throw "${Name}: changed unrelated session data, e.g. color, bitrate, profile or loaded config"
    }
    $script:passed++
}

try {
    $controller = @{ Action = 'ConfigureHands'; HandSkeletonMode = 'Controller' }
    Test-Case 'controller' $controller $null $false $true
    Test-Case 'separate' @{ Action = 'ConfigureHands'; HandSkeletonMode = 'Separate' } {
        param($session); $session.session_settings.headset.controllers.content.hand_skeleton.content.steamvr_input_2_0 = $false
    } $false $true
    Test-Case 'controllers-disabled' $controller {param($session); $session.session_settings.headset.controllers.enabled = $false} $true
    Test-Case 'skeleton-disabled' $controller {param($session); $session.session_settings.headset.controllers.content.hand_skeleton.enabled = $false} $true
    Test-Case 'server-gestures-enabled' $controller {param($session); $session.session_settings.headset.controllers.content.hand_tracking_interaction.enabled = $true} $true
    Test-Case 'server-gestures-missing' $controller {param($session); $session.session_settings.headset.controllers.content.hand_tracking_interaction.Clear()} $true
    Test-Case 'invalid-flag-type' $controller {param($session); $session.session_settings.headset.controllers.content.hand_skeleton.content.steamvr_input_2_0 = 'false'} $true
    Test-Case 'missing-mode' @{Action = 'ConfigureHands'} $null $true
    Test-Case 'wrong-action' @{Action = 'List'; HandSkeletonMode = 'Controller'} $null $true
    Test-Case 'mixed-color' @{Action = 'ConfigureHands'; HandSkeletonMode = 'Controller'; InputColorMode = 'Linear'} $null $true
    Test-Case 'mixed-quality' @{Action = 'ConfigureHands'; HandSkeletonMode = 'Controller'; BitrateMbps = 80} $null $true
    Test-Case 'invalid-mode' @{Action = 'ConfigureHands'; HandSkeletonMode = 'Unknown'} $null $true
    Test-Case 'unapplied-setting' $controller {param($session, $fixture); $null = New-Item -ItemType File -Path (Join-Path $fixture 'ignore-request')} $true $true
    Write-Output "$passed isolated PCVR hand-setting tests passed. No runtime settings were changed."
} finally {
    # Only delete the generated, verified temp-directory target.
    $resolved = (Resolve-Path -LiteralPath $fixtureRoot).Path
    $tempPrefix = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\') + '\'
    if (-not $resolved.StartsWith($tempPrefix, [StringComparison]::OrdinalIgnoreCase) -or
        (Split-Path $resolved -Leaf) -notmatch '^nerveframe-hand-settings-[0-9a-f]{32}$') {
        throw 'Unexpected fixture cleanup target.'
    }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
