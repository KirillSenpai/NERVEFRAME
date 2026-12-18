# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
# Offline WPF integration test. Only disposable test data and rendered pages are written.
# No calls to the real Host, FFmpeg, driver, ADB, Steam, startup folder or Windows shell.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
if ([Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') { throw 'Run pwsh -STA -File ./scripts/Test-NerveframeHost.ps1' }
$stamp = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfffZ')
$output = Join-Path (Split-Path -Parent $PSScriptRoot) "artifacts/test-results/host-window-$stamp"
$fixture = Join-Path $output 'fixture'
$scripts = Join-Path $fixture 'scripts'
$local = Join-Path $fixture '.local'
$stage = Join-Path $fixture 'driver'
foreach ($dir in $scripts,$local,$stage) { $null = [IO.Directory]::CreateDirectory($dir) }
foreach ($name in 'Open-NerveframeHost.ps1','NerveframeHost.xaml','Open-PcvrSettings.ps1','Open-GameLibrary.ps1') {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $name) -Destination $scripts
}
@{ stagePath=$stage } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $local 'openvr-driver-switch.json')
'{}' | Set-Content -LiteralPath (Join-Path $stage 'stage-info.json')
@{
    session_settings=@{
        video=@{
            transcoding_view_resolution=@{ variant='Absolute'; Absolute=@{width=2144} }
            bitrate=@{ mode=@{variant='ConstantMbps'; ConstantMbps=80} }
            encoder_config=@{ hdr=@{enable_hdr=$false; force_hdr_srgb_correction=$true} }
        }
        headset=@{ controllers=@{ enabled=$true; content=@{
            hand_skeleton=@{enabled=$true; content=@{steamvr_input_2_0=$false}}
            hand_tracking_interaction=@{enabled=$false}
        } } }
    }
} | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath (Join-Path $stage 'session.json')
@'
param([switch]$Lan,[string]$LanAddress,[switch]$Control,[switch]$GameLaunch,[string]$Codec,[int]$Fps,[int]$Bitrate,[int]$DurationSeconds)
$ErrorActionPreference='Stop'
$root = Join-Path (Split-Path -Parent $PSScriptRoot) '.local'
if (Test-Path -LiteralPath (Join-Path $root 'fail')) { throw 'Choose one private IPv4 address with -LanAddress.' }
# Silently suppressed lookups also set HadErrors, e.g. for an exited host.
$null = Get-Process -Id 2147483647 -ErrorAction SilentlyContinue
$log = Join-Path $root 'desktop-host-20000101T010203456Z.stdout.log'
[IO.File]::WriteAllText($log,'')
@{ processId=$PID; processStartedAtUtc=(Get-Process -Id $PID).StartTime.ToUniversalTime().ToString('o')
    status='running'; transport=if($Lan){'lan'}else{'adb'}; codec=$Codec; frameRate=$Fps; bitrate=$Bitrate
    controlPort=if($Control){28283}; gamePort=if($GameLaunch){28284}; durationSeconds=$DurationSeconds
    stdoutPath=$log
} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $root 'desktop-host.json')
'@ | Set-Content -LiteralPath (Join-Path $scripts 'Start-DesktopSession.ps1')
@'
$path = Join-Path (Split-Path -Parent $PSScriptRoot) '.local/desktop-host.json'
@{status='stopped'} | ConvertTo-Json | Set-Content -LiteralPath $path
'@ | Set-Content -LiteralPath (Join-Path $scripts 'Stop-DesktopSession.ps1')
@'
param([ValidateSet('Status','Open','Close','Revoke')][string]$Action)
$path = Join-Path (Split-Path -Parent $PSScriptRoot) '.local/pair.json'
if ($Action -ne 'Status') {
    $data = @{ trusted=$false; connected=$false }
    if ($Action -eq 'Open') { $data.code='01234567'; $data.expiresUtc=[DateTime]::UtcNow.AddMinutes(2).ToString('o') }
    $data | ConvertTo-Json | Set-Content -LiteralPath $path
}
if (Test-Path -LiteralPath $path) { Get-Content -LiteralPath $path -Raw | ConvertFrom-Json }
else { [pscustomobject]@{trusted=$false;connected=$false} }
'@ | Set-Content -LiteralPath (Join-Path $scripts 'Manage-LanPairing.ps1')
@'
param([string]$Action,[string]$StagePath,[string]$ClientHostname,[string]$InputColorMode,[string]$RenderPreset,[int]$BitrateMbps,[string]$HandSkeletonMode)
$ErrorActionPreference='Stop'
if ($StagePath -ne (Join-Path (Split-Path -Parent $PSScriptRoot) 'driver')) { throw 'Invalid test stage' }
if ($Action -eq 'List') { 'quest-sample'; 'ignore this line'; return }
$PSBoundParameters | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $StagePath 'request.json')
'@ | Set-Content -LiteralPath (Join-Path $scripts 'Manage-PcvrClients.ps1')
@'
param([int]$ObserveSeconds,[switch]$NoSave)
if (-not $NoSave -or $ObserveSeconds -ne 6) { throw 'Invalid observation request' }
'{"status":"inspected","appProcessId":1,"observedCounterRates":{"textureLatches":{"status":"measured","ratePerSecond":58}}}'
'@ | Set-Content -LiteralPath (Join-Path $scripts 'Inspect-DesktopSession.ps1')

. (Join-Path $scripts 'Open-NerveframeHost.ps1')
$script:confirm = $false
function Confirm-HostAccess($View, [string]$Message) { $script:confirm }
function Invoke-GameLibraryHost($HostPath,$Operation,$AppId) {
    if ($Operation -eq 'list') {
        '{"runtime":{"appId":250820,"installed":true},"games":[{"appId":450390,"name":"The Lab","installed":true}]}'
    } else { $script:lastLaunch = $AppId }
}
function Get-HostHardware($View) { 'Сведения об оборудовании скрыты для автономного теста.' }
$checks = [Collections.Generic.List[string]]::new()
function Assert-HostUi([bool]$Condition, [string]$Name) {
    if (-not $Condition) { throw "Host window test failed ($Name). Status — $($ui.Message.Text)" }
    $checks.Add($Name)
}
function Invoke-Button([string]$Name) {
    if (-not $ui[$Name].IsEnabled) { throw "Disabled button $Name" }
    $ui[$Name].RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
    if ($view.Task) {
        if (-not $view.Task.Async.AsyncWaitHandle.WaitOne(5000)) { throw "Timeout for $Name" }
        Complete-HostOperation $view
    }
}
function Save-HostPage([string]$Name, [int]$Width=1064, [int]$Height=735) {
    $element = $view.Window.Content
    $size = [Windows.Size]::new($Width,$Height)
    $element.Measure($size)
    $element.Arrange([Windows.Rect]::new($size))
    $element.UpdateLayout()
    $bitmap = [Windows.Media.Imaging.RenderTargetBitmap]::new($Width,$Height,96,96,[Windows.Media.PixelFormats]::Pbgra32)
    $bitmap.Render($element)
    $encoder = [Windows.Media.Imaging.PngBitmapEncoder]::new()
    $encoder.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($bitmap))
    $stream = [IO.File]::Create((Join-Path $output "$Name.png"))
    try { $encoder.Save($stream) } finally { $stream.Dispose() }
}
# Freshly extracted portable installation, no developer configuration.
$portable = Join-Path $output 'portable'
$shell = New-NerveframeHostView $portable
$ui = $shell.Ui
$ui.ReduceMotion.IsChecked = $true
Select-HostPage $shell Stream
Assert-HostUi ([IO.Directory]::Exists($shell.Local) -and -not [IO.File]::Exists((Join-Path $shell.Local 'toolchain.json'))) 'Portable first run creates its local settings directory'
Assert-HostUi ($ui.SessionAction.IsEnabled -and $ui.LanMode.IsChecked -and $ui.AdbMode.Visibility -eq 'Collapsed' -and -not $ui.InspectQuest.IsEnabled) 'LAN remains enabled with no Android tools'
$null = [IO.Directory]::CreateDirectory((Join-Path $portable 'media/bin'))
$null = [IO.Directory]::CreateDirectory((Join-Path $portable 'third_party/ffmpeg'))
[IO.File]::WriteAllText((Join-Path $portable 'media/bin/ffmpeg.exe'),'')
Assert-HostUi ((Get-HostMediaStatus $shell) -like '*установи*') 'Missing FFmpeg provenance is not available'
[IO.File]::WriteAllText((Join-Path $portable 'third_party/ffmpeg/provenance.json'),'{}')
Assert-HostUi ((Get-HostMediaStatus $shell) -like '*найден в комплекте*') 'Portable media layout found pending validation'
[IO.File]::WriteAllText((Join-Path $shell.Local 'media-tools.json'),'{}')
Assert-HostUi ((Get-HostMediaStatus $shell) -like '*проверь путь*') 'Explicit local FFmpeg path takes precedence'
$shell.Window.Close()
@{ adbExe=(Join-Path $stage 'stage-info.json') } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $local 'toolchain.json')
$view = New-NerveframeHostView $fixture
$ui = $view.Ui
# The snapshot PID stands for a process whose identity can be validated locally.
$view.HostPath = (Get-Process -Id $PID).Path
$view.Games.HostPath = Join-Path $stage 'stage-info.json'
$ui.ReduceMotion.IsChecked = $true
$ui.ComputerName.Text = 'NERVEFRAME'
$ui.DisplaySize.Text = 'Основной  ·  3440 × 1440'
$ui.Autorun.IsChecked = $false
$ui.StartInTray.IsChecked = $false
$ui.StartInTray.IsEnabled = $false
$ui.Nic.ItemsSource = @(
    [pscustomobject]@{Label='Автоматически';Address=''}
    [pscustomobject]@{Label='Тестовая сеть';Address='192.168.10.5'}
    [pscustomobject]@{Label='Второй адаптер';Address='10.1.1.7'}
)
$ui.Nic.SelectedIndex = 0
Select-HostPage $view Stream
$settings = Get-DesktopStartParameters $view
Assert-HostUi ($view.Root -eq $fixture -and -not $view.Window.IsVisible) 'The WPF view is isolated and hidden'
$previewTray = New-HostTray $view
try {
    Assert-HostUi (-not $previewTray.Visible -and $previewTray.Icon.Width -eq 32 -and $previewTray.ContextMenuStrip.Items.Count -eq 2) 'Original tray icon and commands initialized offscreen'
} finally {
    $previewTray.ContextMenuStrip.Dispose()
    $previewTray.Icon.Dispose()
    $previewTray.Dispose()
}
Assert-HostUi ($settings.Lan -and $settings.Codec -eq 'av1' -and $settings.Fps -eq 60 -and $settings.DurationSeconds -eq 0) 'LAN and normal Desktop defaults'
Assert-HostUi (-not $settings.Control -and -not $settings.GameLaunch -and -not $ui.PairAction.IsEnabled) 'No implicit input or launch grants before start'
Assert-HostUi ($ui.NicRow.Visibility -eq 'Visible') 'Explicit choice with several adapters'
$ui.Nic.SelectedIndex = 2
Assert-HostUi ((Get-DesktopStartParameters $view).LanAddress -eq '10.1.1.7') 'Pass the chosen adapter to the launcher'
$ui.AdbMode.IsChecked = $true
$ui.AdbDevices.Items.Add('test-device') | Out-Null
$ui.AdbDevices.SelectedIndex = 1
$settings = Get-DesktopStartParameters $view
Assert-HostUi ($settings.DeviceSerial -eq 'test-device' -and -not $settings.Lan -and -not $settings.LanAddress -and $settings.DurationSeconds -eq 1800) 'Select an ADB serial without LAN'
$ui.LanMode.IsChecked = $true
$ui.SessionDuration.SelectedIndex = 0
$ui.Nic.ItemsSource = @([pscustomobject]@{Label='Автоматически';Address=''},[pscustomobject]@{Label='Тестовая сеть';Address='192.168.10.5'})
$ui.Nic.SelectedIndex = 0
Update-HostState $view
Save-HostPage 'Stream'
$ui.Hevc.IsChecked = $true
$ui.Fps30.IsChecked = $true
$ui.Rate.Value = 75
$ui.Control.IsChecked = $true
$ui.GameLaunch.IsChecked = $true
Invoke-Button 'SessionAction'
Assert-HostUi ($view.Metadata -and $ui.Message.Text -like 'Сеанс запущен*' -and $ui.PairAction.IsEnabled -and -not $ui.Profile.IsEnabled) 'Start operation uses actual process identity and waits for next receiver'
Assert-HostUi ($view.Metadata.codec -eq 'hevc' -and $view.Metadata.frameRate -eq 30 -and $view.Metadata.bitrate -eq 75000000 -and $view.Metadata.controlPort -and $view.Metadata.gamePort) 'Selected codec, capture frequency, bitrate, control and games'
Invoke-Button 'PairAction'
Assert-HostUi ($ui.PairCode.Text -eq '0123  4567' -and $ui.PairAction.Content -eq 'Закрыть код') 'Code leading zero, grouped digits and countdown'
Save-HostPage 'Pair'
Invoke-Button 'PairAction'
Assert-HostUi (-not $ui.PairCode.Text -and $ui.PairCodeRow.Visibility -eq 'Collapsed') 'Close pairing window clears the code'
$view.Pair = @{ code='12345678'; expiresUtc=[DateTime]::UtcNow.AddSeconds(-1) }
Update-PairPanel $view
Assert-HostUi (-not $ui.PairCode.Text) 'A stale code cannot remain visible'
@{trusted=$true;connected=$true} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $local 'pair.json')
Update-ConnectionState $view
Update-HostState $view
Assert-HostUi ($ui.Forget.Visibility -eq 'Visible' -and $ui.HeroTitle.Text -eq 'Quest подключён' -and $ui.HostState.Text -eq 'Хост запущен') 'Trust and transport do not claim a running capture'
@('video_encoder=started','video_encoded sequence=20','video_frames encoded=80 sent=74 skipped=6 elapsed_s=1.5') | Set-Content -LiteralPath $view.LogPath
Update-HostState $view
Assert-HostUi ($ui.HostState.Text -eq 'Идёт передача' -and $ui.CaptureStats.Text -like '*Передано 74*') 'Video encoder state and actual Host counters'
'video_encoder=stopped' | Add-Content -LiteralPath $view.LogPath
Update-HostState $view
Assert-HostUi ($ui.HostState.Text -eq 'Хост запущен') 'Stopped encoder clears capture state'
Invoke-Button 'Forget'
Assert-HostUi ($view.Pair.trusted) 'Cancel trust revocation'
$script:confirm = $true
Invoke-Button 'Forget'
Assert-HostUi (-not $view.Pair.trusted) 'Revoke Desktop trust on confirmation'
Invoke-Button 'SessionAction'
Assert-HostUi (-not $view.Metadata -and $ui.Profile.IsEnabled -and -not $ui.PairAction.IsEnabled) 'Stop and restore editable profile'
Assert-HostUi (-not $ui.Control.IsChecked -and -not $ui.GameLaunch.IsChecked) 'Session grants expire on stop'
$second = New-NerveframeHostView $fixture
Assert-HostUi ($second.Ui.ReduceMotion.IsChecked -and $second.Ui.Hevc.IsChecked -and $second.Ui.Rate.Value -eq 75 -and $second.Ui.Fps30.IsChecked) 'Reload saved window preferences'
Assert-HostUi (-not $second.Ui.Control.IsChecked -and -not $second.Ui.GameLaunch.IsChecked) 'Temporary permissions are not saved to disk'
$second.Window.Close()
# Hidden views share an unbound radio group until the window gets an HWND.
$ui.LanMode.IsChecked = $true
$ui.Hevc.IsChecked = $true
$ui.Fps30.IsChecked = $true
$ui.NavGames.IsChecked = $true
$ui.Games.SelectedIndex = 0
Invoke-Button 'RunSteam'
Assert-HostUi ($script:lastLaunch -eq 250820) 'SteamVR uses the runtime action'
Invoke-Button 'RunGame'
Assert-HostUi ($script:lastLaunch -eq 450390) 'The Lab uses the selected game action'
Invoke-Button 'FindPcvr'
Assert-HostUi ($ui.PcvrClients.Items.Count -eq 1 -and -not $ui.TrustPcvr.IsEnabled) 'Filter pending client names without selecting any of them'
$ui.PcvrClients.SelectedIndex = 0
Save-HostPage 'Games' 1064 845
$script:confirm = $false
Invoke-Button 'TrustPcvr'
Assert-HostUi (-not (Test-Path -LiteralPath (Join-Path $stage 'request.json'))) 'Decline PCVR access'
$script:confirm = $true
Invoke-Button 'TrustPcvr'
$req = Read-HostJson (Join-Path $stage 'request.json')
Assert-HostUi ($req.Action -eq 'Trust' -and $req.ClientHostname -ceq 'quest-sample') 'Grant only the explicitly selected PCVR request'
$ui.NavVr.IsChecked = $true
Assert-HostUi ($ui.RenderPreset.SelectedValue -eq 'Balanced' -and $ui.Bitrate.Text -eq '80' -and $ui.InputColorMode.SelectedValue -eq 'Linear' -and $ui.HandMode.SelectedValue -eq 'Controller') 'Read saved driver settings'
Save-HostPage 'Vr' 1064 950
$ui.Bitrate.Text = '201'
Invoke-Button 'ApplyBitrate'
Assert-HostUi ($ui.Message.Text -like 'Битрейт должен*') 'Reject out-of-range values before contacting driver'
foreach ($setting in @(
    @('Render','RenderPreset','Performance','ConfigureQuality','RenderPreset'),
    @('Bitrate','Bitrate','95','ConfigureQuality','BitrateMbps'),
    @('Color','InputColorMode','Automatic','ConfigureColor','InputColorMode'),
    @('Hands','HandMode','Separate','ConfigureHands','HandSkeletonMode')
)) {
    $combo = $ui[$setting[1]]
    if ($combo.IsEditable) { $combo.Text=$setting[2] } else { $combo.SelectedValue=$setting[2] }
    Invoke-Button ('Apply'+$setting[0])
    $req = Read-HostJson (Join-Path $stage 'request.json')
    Assert-HostUi ($req.Action -eq $setting[3] -and $req.($setting[4]) -eq $setting[2]) ('PCVR request ' + $setting[0])
}
$ui.NavDiagnostics.IsChecked = $true
Invoke-Button 'InspectQuest'
Assert-HostUi ($ui.QuestStats.Text -like '*58*') 'Show observed texture rates'
Save-HostPage 'Diagnostics'
$ui.NavSystem.IsChecked = $true
Save-HostPage 'System'
$ui.NavStream.IsChecked = $true
Save-HostPage 'Compact' 876 531
[IO.File]::WriteAllText((Join-Path $local 'fail'),'1')
Invoke-Button 'SessionAction'
Assert-HostUi ($ui.Message.Text -like 'Выбери адаптер*' -and -not $view.Metadata -and -not $view.Task -and $ui.Scroll.IsEnabled) 'Recover UI after a rejected start'
$ui.ReduceMotion.IsChecked = $false
Start-PanelAnimation $view
Assert-HostUi (-not $view.Window.IsVisible) 'Animation remains offscreen during the test'
$view.Window.Close()
@{ type='offline-wpf-fixture'; passed=$checks.Count; checks=$checks; version=$PSVersionTable.PSVersion.ToString() } |
    ConvertTo-Json | Set-Content -LiteralPath (Join-Path $output 'report.json')
Write-Output "Host view tests passed ($($checks.Count)). Fixture pages and checks in $output"
