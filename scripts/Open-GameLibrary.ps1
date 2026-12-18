# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 5.1
[CmdletBinding()]
param([string]$HostPath)

function New-GameLibraryWindow {
    Add-Type -AssemblyName PresentationFramework
    [xml]$layout = @'
<Window xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
        xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
        Title="NERVEFRAME · Библиотека игр" Width="780" Height="610"
        MinWidth="620" MinHeight="500" WindowStartupLocation="CenterScreen"
        Background="#0B1621" Foreground="#EDF7FA" FontFamily="Segoe UI" FontSize="15">
    <Window.Resources>
        <Style TargetType="Button">
            <Setter Property="Background" Value="#193848"/>
            <Setter Property="Foreground" Value="#EDF7FA"/>
            <Setter Property="BorderBrush" Value="#497887"/>
            <Setter Property="Padding" Value="16,9"/>
            <Setter Property="MinHeight" Value="42"/>
            <Setter Property="Template">
                <Setter.Value>
                    <ControlTemplate TargetType="Button">
                        <Border x:Name="Frame" Background="{TemplateBinding Background}"
                                BorderBrush="{TemplateBinding BorderBrush}" BorderThickness="1"
                                Padding="{TemplateBinding Padding}">
                            <ContentPresenter HorizontalAlignment="Center" VerticalAlignment="Center"
                                              RecognizesAccessKey="True"/>
                        </Border>
                        <ControlTemplate.Triggers>
                            <Trigger Property="IsMouseOver" Value="True">
                                <Setter TargetName="Frame" Property="BorderBrush" Value="#79EEE9"/>
                            </Trigger>
                            <Trigger Property="IsKeyboardFocused" Value="True">
                                <Setter TargetName="Frame" Property="BorderBrush" Value="#FFFFFF"/>
                            </Trigger>
                            <Trigger Property="IsPressed" Value="True">
                                <Setter TargetName="Frame" Property="Opacity" Value="0.75"/>
                            </Trigger>
                            <Trigger Property="IsEnabled" Value="False">
                                <Setter TargetName="Frame" Property="Opacity" Value="0.48"/>
                            </Trigger>
                        </ControlTemplate.Triggers>
                    </ControlTemplate>
                </Setter.Value>
            </Setter>
        </Style>
    </Window.Resources>
    <Grid Margin="28" UseLayoutRounding="True">
        <Grid.RowDefinitions>
            <RowDefinition Height="Auto"/>
            <RowDefinition Height="Auto"/>
            <RowDefinition Height="*"/>
            <RowDefinition Height="Auto"/>
        </Grid.RowDefinitions>
        <Grid>
            <StackPanel Margin="0,0,130,20">
                <TextBlock Text="NERVEFRAME / PCVR" Foreground="#79EEE9" FontSize="13" FontWeight="SemiBold"/>
                <TextBlock Text="Библиотека игр" FontSize="32" FontWeight="SemiBold" Margin="0,4,0,0"/>
                <TextBlock Text="Выбери игру для запуска на этом ПК" Foreground="#B1CBD4" Margin="0,4,0,0"/>
            </StackPanel>
            <Button x:Name="RefreshButton" Content="Обновить" HorizontalAlignment="Right" VerticalAlignment="Top"/>
        </Grid>
        <Border Grid.Row="1" BorderBrush="#497887" BorderThickness="2,1,1,1" Background="#112733"
                Padding="14" Margin="0,0,0,16">
            <DockPanel LastChildFill="True">
                <Button x:Name="RuntimeButton" Content="Запустить SteamVR" DockPanel.Dock="Right"
                        IsEnabled="False" Margin="12,0,0,0"/>
                <StackPanel VerticalAlignment="Center">
                    <TextBlock Text="SteamVR" FontWeight="SemiBold"/>
                    <TextBlock x:Name="RuntimeStatus" Text="Проверка установки…" Foreground="#B1CBD4"
                               AutomationProperties.LiveSetting="Polite"/>
                </StackPanel>
            </DockPanel>
        </Border>
        <Border Grid.Row="2" BorderBrush="#365664" BorderThickness="1" Background="#11212D">
            <ListBox x:Name="GameList" AutomationProperties.Name="Игры SteamVR" Background="Transparent"
                     BorderThickness="0" Foreground="#EDF7FA" Padding="6"
                     ScrollViewer.HorizontalScrollBarVisibility="Disabled">
                <ListBox.ItemContainerStyle>
                    <Style TargetType="ListBoxItem">
                        <Setter Property="HorizontalContentAlignment" Value="Stretch"/>
                        <Setter Property="Padding" Value="12,10"/>
                        <Setter Property="Margin" Value="0,0,0,4"/>
                        <Setter Property="Template">
                            <Setter.Value>
                                <ControlTemplate TargetType="ListBoxItem">
                                    <Border x:Name="RowFrame" Background="#172C3A" BorderBrush="Transparent"
                                            BorderThickness="1" Padding="{TemplateBinding Padding}">
                                        <ContentPresenter HorizontalAlignment="Stretch"/>
                                    </Border>
                                    <ControlTemplate.Triggers>
                                        <Trigger Property="IsMouseOver" Value="True">
                                            <Setter TargetName="RowFrame" Property="Background" Value="#203B4A"/>
                                        </Trigger>
                                        <Trigger Property="IsSelected" Value="True">
                                            <Setter TargetName="RowFrame" Property="Background" Value="#1B4250"/>
                                            <Setter TargetName="RowFrame" Property="BorderBrush" Value="#79EEE9"/>
                                        </Trigger>
                                    </ControlTemplate.Triggers>
                                </ControlTemplate>
                            </Setter.Value>
                        </Setter>
                    </Style>
                </ListBox.ItemContainerStyle>
                <ListBox.ItemTemplate>
                    <DataTemplate>
                        <DockPanel>
                            <TextBlock DockPanel.Dock="Right" Text="{Binding InstallLabel}" Foreground="#B1CBD4"
                                       FontSize="13" Margin="14,0,0,0" VerticalAlignment="Center"/>
                            <TextBlock Text="{Binding Name}" TextTrimming="CharacterEllipsis"/>
                        </DockPanel>
                    </DataTemplate>
                </ListBox.ItemTemplate>
            </ListBox>
        </Border>
        <DockPanel Grid.Row="3" Margin="0,16,0,0" LastChildFill="True">
            <Button x:Name="LaunchButton" Content="Запустить игру" DockPanel.Dock="Right" IsEnabled="False"
                    Background="#79EEE9" Foreground="#10252D" FontWeight="SemiBold" Margin="12,0,0,0"/>
            <TextBlock x:Name="Status" Text="Загрузка библиотеки…" Foreground="#B1CBD4" TextWrapping="Wrap"
                       AutomationProperties.LiveSetting="Polite" VerticalAlignment="Center"/>
        </DockPanel>
    </Grid>
</Window>
'@
    $reader = [System.Xml.XmlNodeReader]::new($layout)
    try { [System.Windows.Markup.XamlReader]::Load($reader) }
    finally { $reader.Dispose() }
}

function Invoke-GameLibraryHost {
    param([string]$HostPath, [ValidateSet('list', 'launch')][string]$Operation, [uint32]$AppId)

    $startInfo = [System.Diagnostics.ProcessStartInfo]::new($HostPath)
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    $startInfo.RedirectStandardOutput = $true
    $startInfo.RedirectStandardError = $true
    $startInfo.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    $startInfo.Arguments = if ($Operation -eq 'list') {
        'games list --json'
    } else {
        'games launch ' + $AppId.ToString([System.Globalization.CultureInfo]::InvariantCulture)
    }

    $process = [System.Diagnostics.Process]::new()
    $process.StartInfo = $startInfo
    try {
        if (-not $process.Start()) { throw 'Could not start NERVEFRAME Host.' }
        $stdout = $process.StandardOutput.ReadToEndAsync()
        [void]$process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(5000)) {
            try { $process.Kill() } catch [System.InvalidOperationException] { }
            throw 'NERVEFRAME Host did not respond in time.'
        }
        if ($process.ExitCode -ne 0) { throw 'NERVEFRAME Host rejected the request.' }
        if ($Operation -eq 'list') {
            if (-not $stdout.Wait(1000)) { throw 'NERVEFRAME Host did not finish writing its response.' }
            $stdout.GetAwaiter().GetResult()
        }
    } finally { $process.Dispose() }
}

function Set-GameLibraryButtons {
    param($View)

    $View.RuntimeButton.IsEnabled = $View.RuntimeInstalled
    $View.LaunchButton.IsEnabled = $View.RuntimeInstalled -and $null -ne $View.GameList.SelectedItem -and
        $View.GameList.SelectedItem.Installed
}

function Update-GameLibrary {
    param($View)

    $ErrorActionPreference = 'Stop'
    $selectedId = $View.GameList.SelectedItem.AppId
    $View.RuntimeInstalled = $false
    $View.RuntimeStatus.Text = 'Статус неизвестен'
    $View.GameList.ItemsSource = $null
    Set-GameLibraryButtons $View
    if (-not (Test-Path -LiteralPath $View.HostPath -PathType Leaf)) {
        $View.Status.Text = 'NERVEFRAME Host не найден. Собери Windows-хост и обнови библиотеку.'
        return
    }

    try {
        $data = Invoke-GameLibraryHost $View.HostPath list | ConvertFrom-Json
        if ($data.runtime.appId -ne 250820 -or $data.runtime.installed -isnot [bool] -or $null -eq $data.games) {
            throw 'Unexpected NERVEFRAME Host game library response.'
        }
        $entries = foreach ($game in $data.games) {
            $appId = [uint32]$game.appId
            if ($appId -eq 0 -or $appId -eq 250820 -or [string]::IsNullOrWhiteSpace($game.name) -or
                $game.installed -isnot [bool]) {
                throw 'Unexpected NERVEFRAME Host game entry.'
            }
            [pscustomobject]@{
                AppId = $appId
                Name = $game.name
                Installed = $game.installed
                InstallLabel = if ($game.installed) { 'Установлена' } else { 'Не установлена' }
            }
        }

        $View.RuntimeInstalled = $data.runtime.installed
        $View.RuntimeStatus.Text = if ($View.RuntimeInstalled) { 'Установлен' } else { 'Не найден в Steam' }
        $View.GameList.ItemsSource = @($entries | Sort-Object Name)
        $View.GameList.SelectedValue = $selectedId
        $View.Status.Text = if ($View.GameList.Items.Count -eq 0) {
            'Игры SteamVR не найдены. Установи игру в Steam и обнови список.'
        } elseif (-not $View.RuntimeInstalled) {
            'Установи SteamVR в Steam, чтобы запускать игры.'
        } else {
            'Выбери установленную игру из списка.'
        }
        Set-GameLibraryButtons $View
    } catch {
        $View.Status.Text = 'Не удалось загрузить библиотеку. Проверь установку Steam и нажми «Обновить».'
    }
}

function Start-GameLibraryEntry {
    param($View, [uint32]$AppId)

    $ErrorActionPreference = 'Stop'
    try {
        Invoke-GameLibraryHost $View.HostPath launch $AppId
        $View.Status.Text = 'Запрос на запуск передан Steam.'
    } catch {
        $View.Status.Text = 'Не удалось передать запрос в Steam. Проверь Steam и обнови библиотеку.'
    }
}

function New-GameLibraryView {
    param([string]$HostPath)

    $window = New-GameLibraryWindow
    $view = [pscustomobject]@{
        Window = $window
        HostPath = $HostPath
        RuntimeInstalled = $false
        RefreshButton = $window.FindName('RefreshButton')
        RuntimeButton = $window.FindName('RuntimeButton')
        RuntimeStatus = $window.FindName('RuntimeStatus')
        GameList = $window.FindName('GameList')
        LaunchButton = $window.FindName('LaunchButton')
        Status = $window.FindName('Status')
    }
    $view.GameList.SelectedValuePath = 'AppId'
    foreach ($element in @($window, $view.GameList, $view.RefreshButton, $view.RuntimeButton, $view.LaunchButton)) {
        $element.Tag = $view
    }
    $window.Add_Loaded({ param($sender, $eventArgs) Update-GameLibrary $sender.Tag })
    $view.RefreshButton.Add_Click({ param($sender, $eventArgs) Update-GameLibrary $sender.Tag })
    $view.GameList.Add_SelectionChanged({ param($sender, $eventArgs) Set-GameLibraryButtons $sender.Tag })
    $view.RuntimeButton.Add_Click({
        param($sender, $eventArgs)
        if ($sender.IsEnabled) { Start-GameLibraryEntry $sender.Tag 250820 }
    })
    $view.LaunchButton.Add_Click({
        param($sender, $eventArgs)
        if ($sender.IsEnabled) { Start-GameLibraryEntry $sender.Tag $sender.Tag.GameList.SelectedItem.AppId }
    })
    $view
}

if ($MyInvocation.InvocationName -ne '.') {
    $ErrorActionPreference = 'Stop'
    if ([Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') {
        throw 'Открой библиотеку в Windows PowerShell с параметром -STA.'
    }
    $projectRoot = Split-Path -Parent $PSScriptRoot
    if (-not $HostPath) {
        $HostPath = Join-Path $projectRoot 'artifacts/game-library/openstreamxr-host.exe'
        if (-not (Test-Path -LiteralPath $HostPath -PathType Leaf)) {
            $HostPath = Join-Path $projectRoot 'artifacts/windows-host/openstreamxr-host.exe'
        }
    }
    $HostPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($HostPath)
    $view = New-GameLibraryView $HostPath
    [void]$view.Window.ShowDialog()
}
