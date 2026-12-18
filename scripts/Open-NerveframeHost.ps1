# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
[CmdletBinding()]
param([switch]$AtLogon)

# Resolve actions through the same scripts as the command line. Dot sourcing
# these helpers only defines their view models, no second window is created.
. (Join-Path $PSScriptRoot 'Open-PcvrSettings.ps1')
. (Join-Path $PSScriptRoot 'Open-GameLibrary.ps1')

function Read-HostJson([string]$Path) {
    if (Test-Path -LiteralPath $Path -PathType Leaf) {
        try { Get-Content -LiteralPath $Path -Raw -ErrorAction Stop | ConvertFrom-Json -ErrorAction Stop }
        catch { return $null }
    }
}

function Set-HostNote($View, [string]$Text, [switch]$Warning) {
    $View.Ui.Message.Foreground = if ($Warning) { '#FFC168' } else { '#ACC6DA' }
    $View.Ui.Message.Text = $Text
    $View.Ui.Message.ToolTip = $Text
}

function Set-HostPreferences($View) {
    $ui = $View.Ui
    $settings = [ordered]@{
        version = 1
        transport = if ($ui.LanMode.IsChecked) { 'lan' } else { 'adb' }
        codec = if ($ui.Hevc.IsChecked) { 'hevc' } elseif ($ui.H264.IsChecked) { 'h264' } else { 'av1' }
        frameRate = if ($ui.Fps30.IsChecked) { 30 } else { 60 }
        bitrateMbps = [int]$ui.Rate.Value
        reducedMotion = [bool]$ui.ReduceMotion.IsChecked
        minimizeToTray = [bool]$ui.MinimizeToTray.IsChecked
        startInTray = [bool]$ui.StartInTray.IsChecked
        duration = [int]$ui.SessionDuration.SelectedItem.Tag
    }
    # Remote input and game access are granted per session and never persisted.
    $path = Join-Path $View.Local 'host-window.json'
    $tempPath = "$path.$PID.tmp"
    try {
        $null = [IO.Directory]::CreateDirectory($View.Local)
        [IO.File]::WriteAllText($tempPath, ($settings | ConvertTo-Json), [Text.UTF8Encoding]::new($false))
        [IO.File]::Move($tempPath, $path, $true)
    } catch {
        Set-HostNote $View 'Не удалось сохранить параметры окна. Проверь доступ к папке проекта.' -Warning
    } finally {
        if ([IO.File]::Exists($tempPath)) { [IO.File]::Delete($tempPath) }
    }
}

function Set-HostStartup($View, [bool]$Enabled) {
    $shell = New-Object -ComObject WScript.Shell
    $file = $View.StartupFile
    $link = $shell.CreateShortcut($file)
    if ((Test-Path -LiteralPath $file) -and
        ($link.Description -cne 'NERVEFRAME Host' -or $link.Arguments -notlike '*Open-NerveframeHost.ps1*')) {
        throw 'Ярлык уже занят другим приложением.'
    }
    if ($Enabled) {
        $link.TargetPath = Join-Path $PSHOME 'pwsh.exe'
        $link.WorkingDirectory = $View.Root
        $link.Arguments = '-NoProfile -STA -WindowStyle Hidden -File "{0}" -AtLogon' -f (Join-Path $PSScriptRoot 'Open-NerveframeHost.ps1')
        $link.Description = 'NERVEFRAME Host'
        $link.Save()
    } elseif (Test-Path -LiteralPath $file) {
        Remove-Item -LiteralPath $file -ErrorAction Stop
    }
}

function Get-HostLogPath($View, $Metadata) {
    if (-not $Metadata.stdoutPath) { return }
    $path = [IO.Path]::GetFullPath([string]$Metadata.stdoutPath)
    if ([IO.Path]::GetDirectoryName($path) -eq $View.Local -and
        [IO.Path]::GetFileName($path) -match '^desktop-host-\d{8}T\d{6,9}Z\.stdout\.log$' -and
        (Test-Path -LiteralPath $path -PathType Leaf)) {
        return $path
    }
}

function Get-HostProcessState($View) {
    $meta = Read-HostJson (Join-Path $View.Local 'desktop-host.json')
    if (-not $meta -or $meta.processId -notmatch '^\d+$' -or $meta.status -notin 'running','starting') { return }
    $process = Get-Process -Id $meta.processId -ErrorAction SilentlyContinue
    try {
        if (-not $process -or $process.Path -ne $View.HostPath) { return }
        if ($meta.processStartedAtUtc -and $process.StartTime.ToUniversalTime().Ticks -ne
            ([DateTime]$meta.processStartedAtUtc).ToUniversalTime().Ticks) { return }
        return $meta
    } catch { return }
    finally { if ($process) { $process.Dispose() } }
}

function Get-HostCaptureState([string]$LogPath) {
    $result = @{ Streaming = $false; Text = 'Ожидание приёмника в шлеме.' }
    if (-not $LogPath) { return $result }
    try {
        # Keep UI polling bounded even during a multi-hour stream.
        $stream = [IO.File]::Open($LogPath, 'Open', 'Read', 'ReadWrite,Delete')
        try {
            $count = [int][Math]::Min(16384L, $stream.Length)
            $stream.Position = $stream.Length - $count
            $buffer = [byte[]]::new($count)
            $read = $stream.Read($buffer, 0, $count)
        } finally { $stream.Dispose() }
        foreach ($line in ([Text.Encoding]::UTF8.GetString($buffer, 0, $read) -split '\r?\n')) {
            if ($line -match '^video_encoder=stopped|^video host stopped') {
                $result.Streaming = $false
                $result.Text = 'Передача приостановлена. Ожидание приёмника в шлеме.'
            } elseif ($line -match '^video_encoded sequence=') {
                $result.Streaming = $true
            } elseif ($line -match '^video_frames encoded=(\d+) sent=(\d+) skipped=(\d+) elapsed_s=([\d.]+)') {
                $result.Text = 'Закодировано {0}   ·   Передано {1}   ·   Пропущено {2}   ·   За {3} с' -f
                    $Matches[1], $Matches[2], $Matches[3], $Matches[4]
            }
        }
    } catch { $result.Text = 'Ожидание первого отчёта хоста.' }
    $result
}

function Update-HostNetworks($View) {
    # Auto uses the physical-interface check in Start-DesktopSession. Never
    # choose a VPN or guess a preferred private network if two are present.
    $previous = $View.Ui.Nic.SelectedValue
    $options = @(
        [pscustomobject]@{ Label = 'Автоматически  ·  один активный адаптер'; Address = '' }
        foreach ($adapter in [Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces()) {
            if ($adapter.OperationalStatus -ne 'Up' -or
                $adapter.NetworkInterfaceType -notin 'Ethernet','Wireless80211') { continue }
            try {
                foreach ($entry in $adapter.GetIPProperties().UnicastAddresses) {
                    if ($entry.Address.AddressFamily -ne 'InterNetwork' -or $entry.PrefixLength -lt 8 -or
                        $entry.PrefixLength -gt 30 -or $entry.DuplicateAddressDetectionState -ne 'Preferred') { continue }
                    $ip = $entry.Address.IPAddressToString
                    if ($ip -match '^(10\.|192\.168\.|172\.(1[6-9]|2[0-9]|3[01])\.)') {
                        [pscustomobject]@{ Label = "$($adapter.Name)  ·  $ip"; Address = $ip }
                    }
                }
            } catch [Net.NetworkInformation.NetworkInformationException] {
                # The adapter disappeared during enumeration.
            }
        }
    )
    $View.Ui.Nic.ItemsSource = $options
    if ($previous -and $previous -in $options.Address) { $View.Ui.Nic.SelectedValue = $previous }
    else { $View.Ui.Nic.SelectedIndex = 0 }
}

function Update-TransportPanel($View) {
    $ui = $View.Ui
    $lan = $ui.LanMode.IsChecked
    $ui.PairCard.Visibility = if ($lan) { 'Visible' } else { 'Collapsed' }
    $ui.NicRow.Visibility = if ($lan -and -not $View.Metadata -and ($View.ChooseNic -or $ui.Nic.Items.Count -ne 2)) { 'Visible' } else { 'Collapsed' }
    $ui.AdbCard.Visibility = if ($lan) { 'Collapsed' } else { 'Visible' }
    $ui.SessionDuration.Items[0].IsEnabled = $lan
    if (-not $lan -and $ui.SessionDuration.SelectedIndex -eq 0) { $ui.SessionDuration.SelectedIndex = 2 }
    if (-not $View.Metadata) {
        $ui.HeroHint.Text = if ($lan) { 'Подключи ПК и Quest к одной сети. Выбери разрешения ниже и запусти сеанс.' }
                            else { 'Подключи Quest по USB или Wi-Fi и разреши отладку. Затем запусти сеанс.' }
    }
}

function Update-PairPanel($View) {
    $ui = $View.Ui
    $active = $null -ne $View.Metadata -and $View.Metadata.transport -eq 'lan'
    $pair = $View.Pair
    $seconds = 0
    if ($active -and $pair.code -match '^\d{8}$' -and $pair.expiresUtc) {
        try { $seconds = [int][Math]::Ceiling((([DateTimeOffset]$pair.expiresUtc) - [DateTimeOffset]::UtcNow).TotalSeconds) }
        catch { $seconds = 0 }
    }
    $ui.PairCodeRow.Visibility = if ($seconds -gt 0) { 'Visible' } else { 'Collapsed' }
    $ui.PairCode.Text = ''
    $ui.Forget.Visibility = if ($pair.trusted) { 'Visible' } else { 'Collapsed' }
    $ui.PairAction.Visibility = if ($pair.trusted -and $seconds -le 0) { 'Collapsed' } else { 'Visible' }
    $ui.PairAction.IsEnabled = $active -and -not $View.Task
    $ui.Forget.IsEnabled = -not $View.Task
    $ui.PairAction.Content = if ($seconds -gt 0) { 'Закрыть код' } else { 'Показать код' }
    if ($seconds -gt 0) {
        $ui.PairCode.Text = $pair.code.Insert(4, '  ')
        $ui.Countdown.Text = 'Осталось {0}:{1:00}' -f [int][Math]::Floor($seconds / 60), ($seconds % 60)
        $ui.PairTitle.Text = 'Код сопряжения'
        $ui.PairHint.Text = 'Выбери этот ПК в NERVEFRAME и введи код в Quest.'
    } elseif ($pair.trusted) {
        $ui.PairTitle.Text = 'Доверенный шлем'
        $ui.PairHint.Text = if ($active -and $pair.connected) { 'Доступ к рабочему столу разрешён.' }
                            elseif ($active) { 'Открой NERVEFRAME на сопряжённом Quest.' }
                            else { 'При следующем запуске повторный код не потребуется.' }
    } else {
        $ui.PairTitle.Text = 'Первое подключение'
        $ui.PairHint.Text = if ($active) { 'Покажи код на ПК и введи его в шлеме.' } else { 'Код будет доступен после запуска сеанса.' }
    }
}

function Update-HostState($View) {
    $ui = $View.Ui
    $previousTitle = $ui.HeroTitle.Text
    $wasRunning = $null -ne $View.Metadata
    $meta = Get-HostProcessState $View
    $View.Metadata = $meta
    $running = $null -ne $meta
    $logMeta = if ($running) { $meta } else { Read-HostJson (Join-Path $View.Local 'desktop-host.json') }
    $View.LogPath = Get-HostLogPath $View $logMeta
    $ui.OpenLog.IsEnabled = [bool]$View.LogPath
    $ui.Profile.IsEnabled = -not $running -and -not $View.Task
    $ui.Profile.Visibility = if ($running) { 'Collapsed' } else { 'Visible' }
    $ui.SessionOptions.IsEnabled = $ui.Profile.IsEnabled
    $ui.AdbCard.IsEnabled = $ui.Profile.IsEnabled
    $ui.ActiveProfile.Visibility = if ($running) { 'Visible' } else { 'Collapsed' }
    $ui.SessionAction.IsEnabled = -not $View.Task
    if ($running) {
        if ($meta.transport -eq 'lan') { $ui.LanMode.IsChecked = $true }
        else { $ui.AdbMode.IsChecked = $true }
        $capture = Get-HostCaptureState $View.LogPath
        $connected = if ($meta.transport -eq 'lan') { $View.Pair.connected } else { $capture.Streaming }
        $receiving = $connected -and $capture.Streaming
        $ui.HostState.Text = if ($receiving) { 'Идёт передача' } else { 'Хост запущен' }
        $ui.HostLight.Fill = '#68ECC7'
        $ui.HeroTitle.Text = if ($connected) { 'Quest подключён' } else { 'Ожидание шлема' }
        $ui.HeroHint.Text = if ($receiving) { 'Рабочий стол передаётся на Quest.' }
                            elseif ($connected) { 'Видеоканал открыт. Ожидание данных кодировщика.' }
                            elseif ($meta.transport -eq 'lan' -and -not $View.Pair.trusted) { 'Покажи код сопряжения на ПК и введи его в шлеме.' }
                            elseif ($meta.transport -eq 'lan') { 'Открой NERVEFRAME на сопряжённом Quest в этой сети.' }
                            else { 'Открой NERVEFRAME на Quest. Для новой сессии ADB может потребоваться перезапуск приложения.' }
        $ui.SessionAction.Content = 'Остановить сеанс'
        $ui.SessionAction.Background = '#223A51'
        $ui.SessionAction.Foreground = '#F1F8FF'
        $ui.SessionAction.BorderBrush = '#6C96B7'
        $profile = '{0}  ·  {1} FPS  ·  {2} Мбит/с' -f ([string]$meta.codec).ToUpperInvariant(),$meta.frameRate,($meta.bitrate / 1000000)
        $access = @('Экран')
        if ($meta.controlPort) { $access += 'ввод' }
        if ($meta.gamePort) { $access += 'игры' }
        $ui.ActiveProfile.Text = "Параметры запуска  ·  $profile  ·  " + ($access -join ', ')
        $ui.CaptureStats.Text = $ui.ActiveProfile.Text + [Environment]::NewLine + $capture.Text
    } else {
        if ($wasRunning) {
            $ui.Control.IsChecked = $false
            $ui.GameLaunch.IsChecked = $false
        }
        $ui.HostState.Text = 'Хост остановлен'
        $ui.HostLight.Fill = '#839BB0'
        $ui.HeroTitle.Text = 'Готов к запуску'
        $ui.SessionAction.Content = 'Запустить сеанс'
        $ui.SessionAction.Background = '#63DDFF'
        $ui.SessionAction.Foreground = '#062638'
        $ui.SessionAction.BorderBrush = '#89E8FF'
        $ui.CaptureStats.Text = 'Нет активного сеанса рабочего стола.'
        if ($wasRunning -and -not $View.Task) {
            Set-HostNote $View 'Сеанс завершён. Если это произошло неожиданно, проверь журнал хоста.' -Warning
        }
    }
    Update-TransportPanel $View
    Update-PairPanel $View
    if ($previousTitle -ne $ui.HeroTitle.Text -and $View.Window.IsVisible -and
        -not $ui.ReduceMotion.IsChecked -and [Windows.SystemParameters]::ClientAreaAnimation) {
        $time = [Windows.Duration]::new([timespan]::FromMilliseconds(225))
        $light = [Windows.Media.Animation.DoubleAnimation]::new(.35, 1.0, $time)
        $light.FillBehavior = 'Stop'
        foreach ($target in $ui.HostLight, $ui.HostState, $ui.HeroTitle, $ui.HeroHint) {
            $target.BeginAnimation([Windows.UIElement]::OpacityProperty, $light)
        }
    }
}

function Get-DesktopStartParameters($View) {
    $ui = $View.Ui
    $options = @{
        Codec = if ($ui.Hevc.IsChecked) { 'hevc' } elseif ($ui.H264.IsChecked) { 'h264' } else { 'av1' }
        Fps = if ($ui.Fps30.IsChecked) { 30 } else { 60 }
        Bitrate = [int]$ui.Rate.Value * 1000000
        DurationSeconds = [int]$ui.SessionDuration.SelectedItem.Tag
    }
    if ($ui.Control.IsChecked) { $options.Control = $true }
    if ($ui.GameLaunch.IsChecked) { $options.GameLaunch = $true }
    if ($ui.LanMode.IsChecked) {
        $options.Lan = $true
        if ($ui.Nic.SelectedValue) { $options.LanAddress = [string]$ui.Nic.SelectedValue }
    }
    elseif ($ui.AdbDevices.SelectedIndex -gt 0) { $options.DeviceSerial = [string]$ui.AdbDevices.SelectedItem }
    $options
}

function New-HostOperation([string]$ScriptName, [hashtable]$Parameters) {
    # Never build command strings from device names, paths, slider values or codes.
    $command = [PowerShell]::Create()
    try {
        $null = $command.AddCommand((Join-Path $PSScriptRoot $ScriptName)).AddParameters($Parameters)
        $async = $command.BeginInvoke()
        @{ Command = $command; Async = $async }
    } catch {
        $command.Dispose()
        throw
    }
}

function Start-HostOperation($View, [string]$Kind, [string]$ScriptName, [hashtable]$Parameters) {
    if ($View.Task) { return }
    try {
        $task = New-HostOperation $ScriptName $Parameters
        $task.Kind = $Kind
        $View.Task = $task
        Set-HostNote $View 'Выполняется…'
        $View.Ui.Scroll.IsEnabled = $false
        Update-HostState $View
    } catch {
        Set-HostNote $View 'Не удалось начать операцию. Проверь комплект NERVEFRAME Host.' -Warning
    }
}

function Get-PairState($Result) {
    $pair = @($Result)[-1]
    if ($pair.trusted -isnot [bool] -or $pair.connected -isnot [bool]) { throw 'Invalid pairing status' }
    # Only the ephemeral code and its expiry are ever shown. Do not retain tokens.
    @{
        trusted = $pair.trusted
        connected = $pair.connected
        code = if ([string]$pair.code -cmatch '^\d{8}$') { [string]$pair.code } else { '' }
        expiresUtc = $pair.expiresUtc
    }
}

function Set-PendingPcvrClients($View, $Names, [string]$Hint) {
    $ui = $View.Ui
    $pending = @($Names | Where-Object { $_ -is [string] -and $_ -cmatch '\A[A-Za-z0-9][A-Za-z0-9._-]{0,252}\z' })
    $ui.PcvrClients.ItemsSource = $pending
    $ui.PcvrClients.SelectedIndex = -1
    $ui.TrustPcvr.IsEnabled = $false
    $ui.TrustRow.Visibility = if ($pending.Count) { 'Visible' } else { 'Collapsed' }
    $ui.PcvrClientsHint.Text = if ($pending.Count) { 'Выбери имя своего шлема. При сомнениях оставь запрос без ответа.' } else { $Hint }
    $ui.PcvrClientsHint.Visibility = if ($ui.PcvrClientsHint.Text) { 'Visible' } else { 'Collapsed' }
}

function Confirm-HostAccess($View, [string]$Message) {
    [Windows.MessageBox]::Show($View.Window, $Message, 'NERVEFRAME Host', 'YesNo', 'Question', 'No') -eq 'Yes'
}

function Request-PcvrAccess($View, [ValidateSet('List', 'Trust')][string]$Action) {
    $options = @{ Action=$Action }
    if ($Action -eq 'List') {
        Set-PendingPcvrClients $View @() ''
        try { $View.PendingStage = Resolve-PcvrSettingsStage }
        catch {
            Set-HostNote $View 'Не найден установленный драйвер NERVEFRAME для SteamVR.' -Warning
            return
        }
    } else {
        $client = $View.Ui.PcvrClients.SelectedItem
        if (-not $View.PendingStage -or -not $client) { return }
        if (-not (Confirm-HostAccess $View "Разрешить подключение «$client» к PCVR? Доверяй только известному шлему. Отзыв кода рабочего стола не отменяет это разрешение.")) { return }
        $options.ClientHostname = [string]$client
    }
    $options.StagePath = $View.PendingStage
    Start-HostOperation $View $Action 'Manage-PcvrClients.ps1' $options
}

function Update-ConnectionState($View) {
    if ($View.Task -or -not $View.Ui.LanMode.IsChecked) { return }
    $path = Join-Path $PSScriptRoot 'Manage-LanPairing.ps1'
    if (-not (Test-Path -LiteralPath $path)) { return }
    try {
        $View.Pair = Get-PairState (& $path -Action Status)
        $View.PairError = $false
    } catch {
        $View.Pair = @{}
        if (-not $View.PairError) { Set-HostNote $View 'Состояние сопряжения недоступно. Проверь файлы хоста.' -Warning }
        $View.PairError = $true
    }
}

function Complete-HostOperation($View) {
    $task = $View.Task
    if (-not $task -or -not $task.Async.IsCompleted) { return }
    # WPF coerces every child IsEnabled to false on a disabled ancestor.
    # Restore the panel before reading the driver's per-setting gates.
    $View.Ui.Scroll.IsEnabled = $true
    try {
        $result = $task.Command.EndInvoke($task.Async)
        # HadErrors also includes intentionally suppressed probes, e.g.
        # looking up a stale PID from the previous Desktop session.
        if ($task.Command.Streams.Error.Count -and $task.Kind -ne 'Inspect') {
            throw 'Operation failed'
        }
        switch ($task.Kind) {
            Start {
                Set-HostNote $View 'Сеанс запущен. Для остановки передачи нажми «Остановить сеанс».'
            }
            Stop {
                $View.Pair = @{}
                $View.Ui.Control.IsChecked = $false
                $View.Ui.GameLaunch.IsChecked = $false
                Set-HostNote $View 'Передача рабочего стола остановлена.'
            }
            List {
                Set-PendingPcvrClients $View $result 'Нет новых запросов от шлемов.'
                Set-HostNote $View 'Запросы на подключение к PCVR обновлены.'
            }
            Trust {
                Set-PendingPcvrClients $View @() 'Разрешение сохранено в драйвере SteamVR.'
                Set-HostNote $View 'Драйвер подтвердил доступ выбранного шлема к PCVR.'
            }
            { $_ -in 'Open','Close','Revoke' } {
                $View.Pair = Get-PairState $result
                $message = switch ($task.Kind) {
                    Open { 'Код действует две минуты. Введи его только на своём Quest.' }
                    Close { 'Сопряжение по этому коду закрыто.' }
                    Revoke { 'Доступ шлема к рабочему столу по сети отозван.' }
                }
                Set-HostNote $View $message
            }
            Inspect {
                $report = ($result -join [Environment]::NewLine) | ConvertFrom-Json
                if ($report.status -ne 'inspected') { throw 'Device unavailable' }
                if (-not $report.appProcessId) {
                    $View.Ui.QuestStats.Text = 'Quest доступен. Для проверки потока открой NERVEFRAME.'
                } else {
                    $info = @()
                    if ($report.video.decoderMatchesLatestSession) {
                        $decoder = $report.video.decoder
                        $info += '{0}   ·   {1} × {2}   ·   {3}' -f $decoder.codec,$decoder.width,$decoder.height,$decoder.name
                    }
                    $rates = $report.observedCounterRates
                    foreach ($metric in 'decoderSurfaceReleases','textureLatches') {
                        if ($rates.$metric.status -eq 'measured') {
                            $label = if ($metric -eq 'textureLatches') { 'Обновлений текстуры' } else { 'Выходов декодера' }
                            $info += "$label / с   ·   $($rates.$metric.ratePerSecond)"
                        }
                    }
                    if ($info.Count -eq 0) { $info += 'Приложение открыто. Для оценки Desktop недостаточно свежих кадров.' }
                    $View.Ui.QuestStats.Text = $info -join [Environment]::NewLine
                }
                Set-HostNote $View 'Проверка Quest завершена. Показаны счётчики видеотракта.'
            }
            default {
                Update-PcvrPanel $View
                $message = switch ($task.Kind) {
                    Render { 'Профиль сохранён. Перезапусти игру и SteamVR для нового разрешения.' }
                    Bitrate { 'Постоянный битрейт сохранён. Проверь качество в той же сцене.' }
                    Color { 'Режим SDR сохранён для всех игр. Выйди в Desktop и повторно войди в PCVR.' }
                    Hands { 'Режим передачи рук сохранён. Перезапусти игру и SteamVR.' }
                }
                Set-HostNote $View $message
            }
        }
    } catch {
        $problem = $_.Exception.Message
        $message = switch ($task.Kind) {
            Start {
                if ($problem -like '*Choose one private IPv4*') {
                    $View.ChooseNic = $true
                    Update-HostNetworks $View
                    'Выбери адаптер в сети Quest. Для подключения нужен частный адрес IPv4.'
                }
                elseif ($problem -like '*media tools*' -or $problem -like '*FFmpeg*') { 'Компонент FFmpeg недоступен. Проверь установку видеокомпонентов.' }
                elseif ($View.Ui.LanMode.IsChecked) { 'Запуск не удался. Проверь сборку хоста, FFmpeg и доступность локальной сети.' }
                else { 'Проверь, что Quest доступен по ADB, отладка разрешена и приложение установлено.' }
            }
            Stop { 'Остановка не подтверждена. Проверь состояние процесса и журнал хоста.' }
            Inspect { 'Quest недоступен. Проверь подключение через ADB и разрешение отладки.' }
            { $_ -in 'List','Trust' } {
                Set-PendingPcvrClients $View @() 'Запусти SteamVR с драйвером NERVEFRAME, затем обнови запросы.'
                'Не удалось подтвердить состояние доступа к PCVR.'
            }
            { $_ -in 'Open','Close','Revoke' } { 'Не удалось изменить сопряжение. Обнови состояние локального сеанса.' }
            default { 'Настройки не применены. Запусти SteamVR с драйвером NERVEFRAME и проверь выбранный режим.' }
        }
        Set-HostNote $View $message -Warning
    } finally {
        $task.Command.Dispose()
        $View.Task = $null
        Update-ConnectionState $View
        $View.Metadata = $null
        Update-HostState $View
    }
}

function Update-PcvrPanel($View) {
    $ui = $View.Ui
    Update-PcvrSettings $View.Vr
    $ui.ApplyHands.IsEnabled = $false
    $ui.CurrentHands.Text = 'Настройки скелета недоступны.'
    if (-not $ui.ApplyRender.IsEnabled) {
        Set-HostNote $View $ui.Message.Text -Warning
        return
    }
    $session = Read-HostJson (Join-Path $View.Vr.StagePath 'session.json')
    $controllers = $session.session_settings.headset.controllers
    $skel = $controllers.content.hand_skeleton
    if ($controllers.enabled -and $skel.enabled -and $skel.content.steamvr_input_2_0 -is [bool] -and
        $controllers.content.hand_tracking_interaction.enabled -eq $false) {
        $ui.HandMode.SelectedValue = if ($skel.content.steamvr_input_2_0) { 'Separate' } else { 'Controller' }
        $ui.CurrentHands.Text = 'Сохранено в драйвере  ·  ' + $ui.HandMode.SelectedItem.Label
        $ui.ApplyHands.IsEnabled = $true
    } else {
        $ui.HandMode.SelectedIndex = -1
        $ui.CurrentHands.Text = 'Нужны активные контроллеры и скелет с выключенными серверными жестами.'
    }
}

function Set-PcvrValue($View, [string]$Setting) {
    $ui = $View.Ui
    $options = @{ StagePath = $View.Vr.StagePath; Action = 'ConfigureQuality' }
    switch ($Setting) {
        'Render' {
            if (-not $ui.RenderPreset.SelectedValue) {
                Set-HostNote $View 'Выбери профиль рендера.' -Warning
                return
            }
            $options.RenderPreset = $ui.RenderPreset.SelectedValue
        }
        'Bitrate' {
            $number = 0
            if (-not [int]::TryParse($ui.Bitrate.Text, [ref]$number) -or $number -lt 10 -or $number -gt 200) {
                Set-HostNote $View 'Битрейт должен быть целым числом от 10 до 200 Мбит/с.' -Warning
                return
            }
            $options.BitrateMbps = $number
        }
        'Color' {
            $options.Action = 'ConfigureColor'
            $options.InputColorMode = $ui.InputColorMode.SelectedValue
        }
        'Hands' {
            $options.Action = 'ConfigureHands'
            $options.HandSkeletonMode = $ui.HandMode.SelectedValue
        }
    }
    Start-HostOperation $View $Setting 'Manage-PcvrClients.ps1' $options
}

function Get-HostMediaStatus($View) {
    # This is a layout check. The session script verifies the local media files.
    $config = Join-Path $View.Local 'media-tools.json'
    if ([IO.File]::Exists($config)) {
        $media = Read-HostJson $config
        if ($media.ffmpegExe -and [IO.File]::Exists($media.ffmpegExe)) { return 'FFmpeg  ·  доступен' }
        return 'FFmpeg  ·  проверь путь в локальной конфигурации'
    }
    if ([IO.File]::Exists((Join-Path $View.Root 'media/bin/ffmpeg.exe')) -and
        [IO.File]::Exists((Join-Path $View.Root 'third_party/ffmpeg/provenance.json'))) {
        return 'FFmpeg  ·  найден в комплекте, проверка при запуске'
    }
    'FFmpeg  ·  установи видеокомпоненты хоста'
}

function Get-HostHardware($View) {
    $names = @(Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0*' -ErrorAction SilentlyContinue |
        Where-Object { $_.DriverDesc -and $_.MatchingDeviceId -like 'pci*' } |
        Select-Object -ExpandProperty DriverDesc -Unique)
    $cpu = Get-ItemPropertyValue 'HKLM:\HARDWARE\DESCRIPTION\System\CentralProcessor\0' -Name ProcessorNameString -ErrorAction SilentlyContinue
    $os = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -ErrorAction SilentlyContinue
    $hardware = @(
        ('Windows  ·  {0}  ·  {1}.{2}' -f $os.DisplayVersion, $os.CurrentBuild, $os.UBR)
        if ($cpu) { $cpu.Trim() }
        $names
        Get-HostMediaStatus $View
        if ([IO.File]::Exists($View.HostPath)) { 'NERVEFRAME Host  ·  установлен' } else { 'NERVEFRAME Host  ·  отсутствует исполняемый файл' }
        foreach ($adapter in [Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces()) {
            if ($adapter.OperationalStatus -eq 'Up' -and $adapter.NetworkInterfaceType -in ('Ethernet','Wireless80211') -and $adapter.Speed -gt 0) {
                '{0}  ·  линк {1:N0} Мбит/с' -f $adapter.Name, ($adapter.Speed / 1000000)
            }
        }
    )
    $hardware -join [Environment]::NewLine
}

function Update-AdbSelection($View) {
    $ui = $View.Ui
    $config = Read-HostJson (Join-Path $View.Local 'toolchain.json')
    if (-not $config.adbExe -or -not (Test-Path -LiteralPath $config.adbExe)) {
        Set-HostNote $View 'ADB не найден. Проверь локальный путь к инструментам Android.' -Warning
        return
    }
    $process = [Diagnostics.Process]::new()
    $process.StartInfo = [Diagnostics.ProcessStartInfo]::new($config.adbExe)
    $process.StartInfo.ArgumentList.Add('devices')
    $process.StartInfo.UseShellExecute = $false
    $process.StartInfo.CreateNoWindow = $true
    $process.StartInfo.RedirectStandardOutput = $true
    $process.StartInfo.RedirectStandardError = $true
    try {
        $null = $process.Start()
        $output = $process.StandardOutput.ReadToEndAsync()
        $null = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(3500)) {
            $process.Kill()
            throw 'Timeout'
        }
        if ($process.ExitCode) { throw 'Device list unavailable' }
        while ($ui.AdbDevices.Items.Count -gt 1) { $ui.AdbDevices.Items.RemoveAt(1) }
        foreach ($line in ($output.GetAwaiter().GetResult() -split '\r?\n')) {
            if ($line -match '^(\S+)\s+device\s*$') { $null = $ui.AdbDevices.Items.Add($Matches[1]) }
        }
        $ui.AdbDevices.SelectedIndex = if ($ui.AdbDevices.Items.Count -eq 2) { 1 } else { 0 }
        if ($ui.AdbDevices.Items.Count -lt 2) {
            Set-HostNote $View 'Нет авторизованного шлема. Подключи Quest и разреши отладку.' -Warning
        } else {
            Set-HostNote $View ('Доступно устройств ADB — ' + ($ui.AdbDevices.Items.Count - 1))
        }
    } catch { Set-HostNote $View 'Список устройств недоступен. Проверь подключение Quest.' -Warning }
    finally { $process.Dispose() }
}

function Start-PanelAnimation($View) {
    $ui = $View.Ui
    if ($ui.ReduceMotion.IsChecked -or -not [Windows.SystemParameters]::ClientAreaAnimation) { return }
    $ease = [Windows.Media.Animation.CubicEase]::new()
    $ease.EasingMode = 'EaseOut'
    $duration = [Windows.Duration]::new([timespan]::FromMilliseconds(210))
    $offset = [Windows.Media.Animation.DoubleAnimation]::new(13.0, 0.0, $duration)
    $offset.EasingFunction = $ease
    $offset.FillBehavior = 'Stop'
    $ui.Body.RenderTransform.BeginAnimation([Windows.Media.TranslateTransform]::YProperty, $offset)
    $fade = [Windows.Media.Animation.DoubleAnimation]::new(.45, 1.0, $duration)
    $fade.FillBehavior = 'Stop'
    $ui.Body.BeginAnimation([Windows.UIElement]::OpacityProperty, $fade)
    if ($ui.NavStream.IsChecked) {
        $reveal = [Windows.Media.Animation.DoubleAnimation]::new(0.0,1.0,[Windows.Duration]::new([timespan]::FromMilliseconds(380)))
        $reveal.FillBehavior = 'Stop'
        $ui.Visor.BeginAnimation([Windows.UIElement]::OpacityProperty, $reveal)
    }
}

function Select-HostPage($View, [string]$Name) {
    $ui = $View.Ui
    $titles = @{ Stream='Подключение'; Games='Игры'; Vr='Качество PCVR'; Diagnostics='Диагностика'; System='Параметры' }
    foreach ($key in $titles.Keys) {
        $ui["$($key)Page"].Visibility = if ($key -eq $Name) { 'Visible' } else { 'Collapsed' }
    }
    $ui.PageTitle.Text = $titles[$Name]
    $ui.Scroll.ScrollToHome()
    switch ($Name) {
        Stream {
            Update-ConnectionState $View
            Update-HostState $View
            Set-HostNote $View 'Разрешения на ввод и запуск игр выбираются перед стартом каждого сеанса.'
        }
        Games {
            Update-GameLibrary $View.Games
            Set-HostNote $View 'В шлеме открой «Войти в PCVR» и дождись подключения к SteamVR.'
        }
        Vr { Update-PcvrPanel $View }
        Diagnostics {
            $ui.Hardware.Text = Get-HostHardware $View
            Update-HostState $View
            Set-HostNote $View 'Скорость сетевого адаптера показывает тип подключения. Пропускная способность до Quest измеряется отдельно.'
        }
        System { Set-HostNote $View 'Настройки окна хранятся на этом ПК.' }
    }
    Start-PanelAnimation $View
}

function Show-HostWindow($View) {
    $View.Window.Show()
    $View.Window.WindowState = 'Normal'
    $null = $View.Window.Activate()
    if ($View.Tray) { $View.Tray.Visible = $false }
}

function Hide-HostWindow($View) {
    if (-not $View.Tray) { return }
    $View.Tray.Visible = $true
    $View.Window.Hide()
}

function New-HostBadge($Window) {
    $visual = [Windows.Media.DrawingVisual]::new()
    $context = $visual.RenderOpen()
    try { $context.DrawImage($Window.FindResource('HostBadge'), [Windows.Rect]::new(0,0,32,32)) }
    finally { $context.Close() }
    $bitmap = [Windows.Media.Imaging.RenderTargetBitmap]::new(32,32,96,96,[Windows.Media.PixelFormats]::Pbgra32)
    $bitmap.Render($visual)
    $bitmap.Freeze()
    $bitmap
}

function New-HostTrayIcon($Bitmap) {
    # A single 32 px PNG in an ICO container, rendered from the WPF badge.
    # Keep both the vector original and its rasterization in memory.
    $encoder = [Windows.Media.Imaging.PngBitmapEncoder]::new()
    $encoder.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($Bitmap))
    $stream = [IO.MemoryStream]::new()
    try {
        $stream.Position = 22
        $encoder.Save($stream)
        $stream.Position = 0
        $prefix = [byte[]]@(0,0, 1,0, 1,0, 32,32,0,0, 1,0, 32,0)
        $stream.Write($prefix,0,$prefix.Length)
        $stream.Write([BitConverter]::GetBytes([int]($stream.Length - 22)),0,4)
        $stream.Write([BitConverter]::GetBytes(22),0,4)
        $stream.Position = 0
        $icon = [Drawing.Icon]::new($stream)
        try { $icon.Clone() } finally { $icon.Dispose() }
    } finally { $stream.Dispose() }
}

function New-HostTray($View) {
    $tray = [Windows.Forms.NotifyIcon]::new()
    $tray.Tag = $View
    $tray.Text = 'NERVEFRAME Host'
    $tray.Icon = New-HostTrayIcon $View.Window.Icon
    $menu = [Windows.Forms.ContextMenuStrip]::new()
    $showItem = $menu.Items.Add('Открыть NERVEFRAME Host')
    $showItem.Tag = $View
    $showItem.Add_Click({ param($sender, $eventArgs) Show-HostWindow $sender.Tag })
    $exitItem = $menu.Items.Add('Закрыть панель')
    $exitItem.Tag = $View
    $exitItem.Add_Click({ param($sender, $eventArgs) $sender.Tag.Window.Close() })
    $tray.ContextMenuStrip = $menu
    $tray.Add_DoubleClick({ param($sender, $eventArgs) Show-HostWindow $sender.Tag })
    $tray
}

function New-NerveframeHostView([string]$Root = (Split-Path -Parent $PSScriptRoot)) {
    Add-Type -AssemblyName PresentationFramework, System.Windows.Forms, System.Drawing
    $file = Join-Path $PSScriptRoot 'NerveframeHost.xaml'
    $xaml = [IO.File]::ReadAllText($file)
    $window = [Windows.Markup.XamlReader]::Parse($xaml)
    $window.Icon = New-HostBadge $window
    $ui = @{}
    foreach ($match in [regex]::Matches($xaml, 'x:Name="([A-Za-z0-9]+)"')) {
        $name = $match.Groups[1].Value
        $control = $window.FindName($name)
        if ($null -ne $control) { $ui[$name] = $control }
    }
    $local = Join-Path $Root '.local'
    # A portable install has no developer configuration or local state on first run.
    try { $null = [IO.Directory]::CreateDirectory($local) }
    catch { throw 'NERVEFRAME Host requires write access to its local settings folder.' }
    $view = @{
        Window = $window
        Ui = $ui
        Root = $Root
        Local = $local
        HostPath = Join-Path $Root 'artifacts/windows-host/openstreamxr-host.exe'
        StartupFile = Join-Path ([Environment]::GetFolderPath('Startup')) 'NERVEFRAME Host.lnk'
        Task = $null
        Pair = @{}
        Tick = 0
    }
    $window.Tag = $view
    $window.MaxHeight = [Windows.SystemParameters]::WorkArea.Height
    if ($window.Height -gt $window.MaxHeight) { $window.Height = $window.MaxHeight }
    $ui.ComputerName.Text = [Environment]::MachineName
    $ui.HostVersion.Text = 'Панель  ·  0.7.0'
    Update-HostNetworks $view
    $bounds = [Windows.Forms.Screen]::PrimaryScreen.Bounds
    $ui.DisplaySize.Text = 'Основной  ·  {0} × {1}' -f $bounds.Width, $bounds.Height
    $toolchain = Read-HostJson (Join-Path $local 'toolchain.json')
    $hasAdb = $toolchain.adbExe -and [IO.File]::Exists($toolchain.adbExe)
    if (-not $hasAdb) {
        $ui.AdbMode.Visibility = 'Collapsed'
        $ui.InspectQuest.IsEnabled = $false
        $ui.QuestStats.Text = 'Для проверки логов Quest нужен комплект разработчика с ADB. По локальной сети рабочий стол доступен без ADB.'
    }
    $settings = Read-HostJson (Join-Path $local 'host-window.json')
    if ($settings.version -eq 1) {
        if ($hasAdb -and $settings.transport -eq 'adb') { $ui.AdbMode.IsChecked = $true }
        if ($settings.codec -in 'av1','hevc','h264') { $ui[$settings.codec].IsChecked = $true }
        if ($settings.frameRate -eq 30) { $ui.Fps30.IsChecked = $true }
        if ($settings.bitrateMbps -ge 5 -and $settings.bitrateMbps -le 200) { $ui.Rate.Value = [int]$settings.bitrateMbps }
        $ui.ReduceMotion.IsChecked = $settings.reducedMotion -eq $true
        $ui.MinimizeToTray.IsChecked = $settings.minimizeToTray -eq $true
        $ui.StartInTray.IsChecked = $settings.startInTray -eq $true
        foreach ($item in $ui.SessionDuration.Items) {
            if ([int]$item.Tag -eq $settings.duration) { $ui.SessionDuration.SelectedItem = $item }
        }
    }
    $ui.Autorun.IsChecked = Test-Path -LiteralPath $view.StartupFile
    $ui.StartInTray.IsEnabled = $ui.Autorun.IsChecked
    $ui.RateValue.Text = "$([int]$ui.Rate.Value) Мбит/с"
    foreach ($item in $ui.Values) {
        if ($item -is [Windows.Controls.Primitives.ButtonBase] -or $item -is [Windows.Controls.Primitives.RangeBase] -or
            $item -is [Windows.Controls.Primitives.Selector]) { $item.Tag = $view }
    }
    $view.Games = @{
        HostPath = $view.HostPath
        RuntimeInstalled = $false
        RuntimeButton = $ui.RunSteam
        RuntimeStatus = $ui.SteamState
        GameList = $ui.Games
        LaunchButton = $ui.RunGame
        Status = $ui.GamesStatus
    }
    $ui.Games.SelectedValuePath = 'AppId'
    $view.Vr = @{ StagePath = $null; Status = $ui.Message }
    foreach ($name in 'ApplyRender','ApplyBitrate','ApplyColor','CurrentRender','CurrentColor','CurrentBitrate','InputColorMode','RenderPreset','Bitrate') {
        $view.Vr[$name] = $ui[$name]
    }
    $ui.RenderPreset.ItemsSource = @(
        [pscustomobject]@{ Name = 'Detail'; Label = 'Высокая детализация  ·  2688 px на глаз' }
        [pscustomobject]@{ Name = 'Balanced'; Label = 'Баланс  ·  2144 px на глаз' }
        [pscustomobject]@{ Name = 'Performance'; Label = 'Сложные сцены  ·  1792 px на глаз' }
    )
    $ui.Bitrate.ItemsSource = @('30', '60', '80', '100', '120', '150', '200')
    $ui.InputColorMode.ItemsSource = @(
        [pscustomobject]@{ Name = 'Automatic'; Label = 'Автоматически' }
        [pscustomobject]@{ Name = 'Linear'; Label = 'Линейный вход  ·  совместимость DLSS' }
    )
    $ui.HandMode.ItemsSource = @(
        [pscustomobject]@{ Name = 'Controller'; Label = 'Скелет на контроллерах' }
        [pscustomobject]@{ Name = 'Separate'; Label = 'Отдельные устройства кистей' }
    )
    foreach ($name in 'Stream','Games','Vr','Diagnostics','System') {
        $ui["Nav$name"].Add_Checked({
            param($sender, $eventArgs)
            Select-HostPage $sender.Tag $sender.Name.Substring(3)
        })
    }
    foreach ($radio in $ui.LanMode,$ui.AdbMode) {
        $radio.Add_Checked({
            param($sender, $eventArgs)
            if ($sender.Tag.Ui.LanMode.IsChecked) { Update-HostNetworks $sender.Tag }
            Update-TransportPanel $sender.Tag
            Update-ConnectionState $sender.Tag
            Update-PairPanel $sender.Tag
        })
    }
    $ui.Rate.Add_ValueChanged({ param($sender, $eventArgs) $sender.Tag.Ui.RateValue.Text = "$([int]$sender.Value) Мбит/с" })
    $ui.RefreshNic.Add_Click({
        param($sender, $eventArgs)
        Update-HostNetworks $sender.Tag
        Update-TransportPanel $sender.Tag
    })
    $ui.Autorun.Add_Click({
        param($sender, $eventArgs)
        try {
            Set-HostStartup $sender.Tag $sender.IsChecked
            $sender.Tag.Ui.StartInTray.IsEnabled = $sender.IsChecked
            Set-HostNote $sender.Tag 'Настройки автозапуска сохранены.'
        } catch {
            $sender.IsChecked = -not $sender.IsChecked
            Set-HostNote $sender.Tag 'Не удалось изменить ярлык в папке автозагрузки Windows.' -Warning
        }
    })
    $ui.SessionAction.Add_Click({
        param($sender, $eventArgs)
        $view = $sender.Tag
        $previousPid = $view.Metadata.processId
        Update-HostState $view
        if ($previousPid -ne $view.Metadata.processId) {
            Set-HostNote $view 'Состояние сеанса изменилось. Проверь параметры и повтори действие.' -Warning
            return
        }
        if ($view.Metadata) {
            Start-HostOperation $view Stop 'Stop-DesktopSession.ps1' @{}
        } else {
            Set-HostPreferences $view
            Start-HostOperation $view Start 'Start-DesktopSession.ps1' (Get-DesktopStartParameters $view)
        }
    })
    $ui.PairAction.Add_Click({
        param($sender, $eventArgs)
        $action = if ($sender.Tag.Ui.PairCodeRow.Visibility -eq 'Visible') { 'Close' } else { 'Open' }
        Start-HostOperation $sender.Tag $action 'Manage-LanPairing.ps1' @{Action=$action}
    })
    $ui.Forget.Add_Click({
        param($sender, $eventArgs)
        if (Confirm-HostAccess $sender.Tag 'Отключить Quest от рабочего стола и отозвать доступ по сети? Для нового подключения понадобится код. Доверие драйвера PCVR сохранится.') {
            Start-HostOperation $sender.Tag 'Revoke' 'Manage-LanPairing.ps1' @{Action='Revoke'}
        }
    })
    $ui.FindAdb.Add_Click({ param($sender, $eventArgs) Update-AdbSelection $sender.Tag })
    $ui.RefreshGames.Add_Click({ param($sender, $eventArgs) Update-GameLibrary $sender.Tag.Games })
    $ui.FindPcvr.Add_Click({ param($sender, $eventArgs) Request-PcvrAccess $sender.Tag List })
    $ui.PcvrClients.Add_SelectionChanged({
        param($sender, $eventArgs)
        $sender.Tag.Ui.TrustPcvr.IsEnabled = $null -ne $sender.SelectedItem
    })
    $ui.TrustPcvr.Add_Click({ param($sender, $eventArgs) Request-PcvrAccess $sender.Tag Trust })
    $ui.Games.Add_SelectionChanged({ param($sender, $eventArgs) Set-GameLibraryButtons $sender.Tag.Games })
    $ui.RunSteam.Add_Click({ param($sender, $eventArgs) Start-GameLibraryEntry $sender.Tag.Games 250820 })
    $ui.RunGame.Add_Click({ param($sender, $eventArgs) Start-GameLibraryEntry $sender.Tag.Games $sender.Tag.Ui.Games.SelectedItem.AppId })
    $ui.RefreshVr.Add_Click({ param($sender, $eventArgs) Update-PcvrPanel $sender.Tag })
    foreach ($setting in 'Render','Bitrate','Color','Hands') {
        $ui["Apply$setting"].Add_Click({ param($sender, $eventArgs) Set-PcvrValue $sender.Tag $sender.Name.Substring(5) })
    }
    $ui.OpenLog.Add_Click({
        param($sender, $eventArgs)
        if ($sender.Tag.LogPath -and (Test-Path -LiteralPath $sender.Tag.LogPath -PathType Leaf)) {
            $editor = [Diagnostics.ProcessStartInfo]::new((Join-Path ([Environment]::SystemDirectory) 'notepad.exe'))
            $editor.ArgumentList.Add($sender.Tag.LogPath)
            try { [Diagnostics.Process]::Start($editor).Dispose() }
            catch { Set-HostNote $sender.Tag 'Не удалось открыть журнал в Блокноте.' -Warning }
        }
    })
    $ui.InspectQuest.Add_Click({
        param($sender, $eventArgs)
        $options = @{ ObserveSeconds = 6; NoSave = $true }
        if ($sender.Tag.Metadata.deviceSerial) { $options.DeviceSerial = $sender.Tag.Metadata.deviceSerial }
        elseif ($sender.Tag.Ui.AdbDevices.SelectedIndex -gt 0) { $options.DeviceSerial = [string]$sender.Tag.Ui.AdbDevices.SelectedItem }
        Start-HostOperation $sender.Tag Inspect 'Inspect-DesktopSession.ps1' $options
    })
    $ui.HideToTray.Add_Click({ param($sender, $eventArgs) Hide-HostWindow $sender.Tag })
    $window.Add_StateChanged({
        param($sender, $eventArgs)
        if ($sender.WindowState -eq 'Minimized' -and $sender.Tag.Ui.MinimizeToTray.IsChecked) { Hide-HostWindow $sender.Tag }
    })
    $window.Add_Closing({
        param($sender, $eventArgs)
        if ($sender.Tag.Task) {
            $eventArgs.Cancel = $true
            Show-HostWindow $sender.Tag
            Set-HostNote $sender.Tag 'Дождись завершения текущей операции перед закрытием панели.' -Warning
        }
    })
    $view
}

function Start-NerveframeWindow {
    if ([Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') { throw 'Запусти панель через NERVEFRAME Host.cmd.' }
    $created = $false
    $signal = [Threading.EventWaitHandle]::new($false, 'AutoReset', 'Local\NERVEFRAME.Host.Show', [ref]$created)
    try {
        if (-not $created) {
            $null = $signal.Set()
            return
        }
        $view = New-NerveframeHostView
        $view.Tray = New-HostTray $view
        $timer = [Windows.Threading.DispatcherTimer]::new()
        $timer.Interval = [TimeSpan]::FromMilliseconds(250)
        $timer.Add_Tick({
            if ($signal.WaitOne(0)) { Show-HostWindow $view }
            if ($view.Task) { Complete-HostOperation $view }
            $view.Tick++
            if ($view.Window.IsVisible -and $view.Tick % 4 -eq 0) {
                if ($view.Tick % 12 -eq 0) { Update-ConnectionState $view }
                Update-HostState $view
            }
        })
        $view.Window.Add_Closed({
            $timer.Stop()
            Set-HostPreferences $view
            [Windows.Threading.Dispatcher]::CurrentDispatcher.InvokeShutdown()
        })
        Select-HostPage $view Stream
        if ($AtLogon -and $view.Ui.StartInTray.IsChecked) { Hide-HostWindow $view }
        else { $view.Window.Show() }
        $timer.Start()
        [Windows.Threading.Dispatcher]::Run()
    } finally {
        if ($view.Tray) {
            $view.Tray.Visible = $false
            $view.Tray.ContextMenuStrip.Dispose()
            $view.Tray.Icon.Dispose()
            $view.Tray.Dispose()
        }
        $signal.Dispose()
    }
}

if ($MyInvocation.InvocationName -ne '.') {
    $ErrorActionPreference = 'Stop'
    try { Start-NerveframeWindow }
    catch {
        Add-Type -AssemblyName PresentationFramework
        $detail = if ($_.Exception.Message -like '*requires write access*') {
            'Для настроек NERVEFRAME Host нужен доступ на запись. Распакуй комплект в свою папку и повтори запуск.'
        } else { 'Не удалось открыть NERVEFRAME Host. Проверь комплект файлов и PowerShell 7.' }
        [void][Windows.MessageBox]::Show($detail, 'NERVEFRAME Host', 'OK', 'Error')
        throw
    }
}
