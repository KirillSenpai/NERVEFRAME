# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
[CmdletBinding()]
param([string]$StagePath)

function New-PcvrSettingsWindow {
    Add-Type -AssemblyName PresentationFramework
    [xml]$layout = @'
<Window xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
        xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
        Title="NERVEFRAME · Качество PCVR" Width="760" Height="820"
        MinWidth="660" MinHeight="620" WindowStartupLocation="CenterScreen"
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
                            <ContentPresenter HorizontalAlignment="Center" VerticalAlignment="Center"/>
                        </Border>
                        <ControlTemplate.Triggers>
                            <Trigger Property="IsMouseOver" Value="True">
                                <Setter TargetName="Frame" Property="BorderBrush" Value="#79EEE9"/>
                            </Trigger>
                            <Trigger Property="IsKeyboardFocused" Value="True">
                                <Setter TargetName="Frame" Property="BorderBrush" Value="#FFFFFF"/>
                            </Trigger>
                            <Trigger Property="IsEnabled" Value="False">
                                <Setter TargetName="Frame" Property="Opacity" Value="0.48"/>
                            </Trigger>
                        </ControlTemplate.Triggers>
                    </ControlTemplate>
                </Setter.Value>
            </Setter>
        </Style>
        <Style TargetType="ComboBox">
            <Setter Property="Foreground" Value="#10252D"/>
            <Setter Property="Background" Value="#E6F2F5"/>
            <Setter Property="Padding" Value="10,7"/>
            <Setter Property="MinHeight" Value="38"/>
        </Style>
    </Window.Resources>
    <ScrollViewer VerticalScrollBarVisibility="Auto" HorizontalScrollBarVisibility="Disabled">
    <Grid Margin="28" UseLayoutRounding="True">
        <Grid.RowDefinitions>
            <RowDefinition Height="Auto"/>
            <RowDefinition Height="Auto"/>
            <RowDefinition Height="Auto"/>
            <RowDefinition Height="Auto"/>
            <RowDefinition Height="*"/>
        </Grid.RowDefinitions>
        <Grid Margin="0,0,0,20">
            <StackPanel Margin="0,0,130,0">
                <TextBlock Text="NERVEFRAME / PCVR" Foreground="#79EEE9" FontSize="13" FontWeight="SemiBold"/>
                <TextBlock Text="Качество изображения" FontSize="30" FontWeight="SemiBold" Margin="0,4,0,0"/>
                <TextBlock Text="Отдельно выбери нагрузку рендера и качество потока" Foreground="#B1CBD4"
                           TextWrapping="Wrap" Margin="0,5,0,0"/>
            </StackPanel>
            <Button x:Name="RefreshButton" Content="Обновить" HorizontalAlignment="Right" VerticalAlignment="Top"/>
        </Grid>
        <Border Grid.Row="1" BorderBrush="#497887" BorderThickness="2,1,1,1" Background="#112733"
                Padding="16" Margin="0,0,0,16">
            <StackPanel>
                <TextBlock Text="Разрешение рендера" FontSize="19" FontWeight="SemiBold"/>
                <TextBlock x:Name="CurrentRender" Text="Чтение настроек…" Foreground="#B1CBD4" Margin="0,5,0,10"/>
                <ComboBox x:Name="RenderPreset" AutomationProperties.Name="Профиль рендера"
                          DisplayMemberPath="Label" SelectedValuePath="Name"/>
                <TextBlock Text="Меньшее разрешение снижает нагрузку сложных сцен и детализацию. Высота сохраняет пропорции изображения."
                           Foreground="#B1CBD4" TextWrapping="Wrap" Margin="0,9,0,8"/>
                <DockPanel LastChildFill="True">
                    <Button x:Name="ApplyRender" Content="Применить рендер" DockPanel.Dock="Right" Margin="12,0,0,0"/>
                    <TextBlock Text="После применения вручную перезапусти игру и SteamVR."
                               Foreground="#F3CA91" TextWrapping="Wrap" VerticalAlignment="Center"/>
                </DockPanel>
            </StackPanel>
        </Border>
        <Border Grid.Row="2" BorderBrush="#497887" BorderThickness="2,1,1,1" Background="#112733"
                Padding="16" Margin="0,0,0,16">
            <StackPanel>
                <TextBlock Text="Битрейт видеопотока" FontSize="19" FontWeight="SemiBold"/>
                <TextBlock x:Name="CurrentBitrate" Text="Чтение настроек…" Foreground="#B1CBD4" Margin="0,5,0,10"/>
                <DockPanel LastChildFill="True">
                    <Button x:Name="ApplyBitrate" Content="Применить битрейт" DockPanel.Dock="Right" Margin="12,0,0,0"/>
                    <ComboBox x:Name="Bitrate" IsEditable="True" AutomationProperties.Name="Битрейт в Мбит/с"/>
                </DockPanel>
                <TextBlock Text="От 10 до 200 Мбит/с. Более высокий битрейт уменьшает артефакты сжатия и повышает требования к сети. Применяется в текущем сеансе."
                           Foreground="#B1CBD4" TextWrapping="Wrap" Margin="0,9,0,0"/>
            </StackPanel>
        </Border>
        <Border Grid.Row="3" BorderBrush="#497887" BorderThickness="2,1,1,1" Background="#112733"
                Padding="16" Margin="0,0,0,16">
            <StackPanel>
                <TextBlock Text="Цвет SDR" FontSize="19" FontWeight="SemiBold"/>
                <TextBlock x:Name="CurrentColor" Text="Чтение настроек…" Foreground="#B1CBD4" Margin="0,5,0,10"/>
                <DockPanel LastChildFill="True">
                    <Button x:Name="ApplyColor" Content="Применить цвет" DockPanel.Dock="Right" Margin="12,0,0,0"/>
                    <ComboBox x:Name="InputColorMode" AutomationProperties.Name="Обработка цвета SDR"
                              DisplayMemberPath="Label" SelectedValuePath="Name"/>
                </DockPanel>
                <TextBlock Text="Действует на драйвер для всех игр. После применения вернись в Desktop и снова войди в PCVR для нового подключения."
                           Foreground="#F3CA91" TextWrapping="Wrap" Margin="0,9,0,0"/>
            </StackPanel>
        </Border>
        <TextBlock Grid.Row="4" x:Name="Status" Text="Загрузка текущих настроек…" Foreground="#B1CBD4"
                   TextWrapping="Wrap" AutomationProperties.LiveSetting="Polite"/>
    </Grid>
    </ScrollViewer>
</Window>
'@
    $reader = [System.Xml.XmlNodeReader]::new($layout)
    try { [System.Windows.Markup.XamlReader]::Load($reader) }
    finally { $reader.Dispose() }
}

function Resolve-PcvrSettingsStage {
    param([string]$StagePath)

    if (-not $StagePath) {
        $projectRoot = Split-Path -Parent $PSScriptRoot
        $statePath = Join-Path $projectRoot '.local/openvr-driver-switch.json'
        if (Test-Path -LiteralPath $statePath -PathType Leaf) {
            $state = Get-Content -LiteralPath $statePath -Raw | ConvertFrom-Json
            $StagePath = $state.stagePath
        }
    }
    if (-not $StagePath -or -not [IO.Path]::IsPathFullyQualified($StagePath)) {
        throw 'Укажи -StagePath с каталогом зарегистрированного драйвера NERVEFRAME.'
    }
    $resolved = (Resolve-Path -LiteralPath $StagePath -ErrorAction Stop).Path
    foreach ($name in @('stage-info.json', 'session.json')) {
        if (-not (Test-Path -LiteralPath (Join-Path $resolved $name) -PathType Leaf)) {
            throw 'В выбранном каталоге нет конфигурации драйвера NERVEFRAME.'
        }
    }
    $resolved
}

function Update-PcvrSettings {
    param($View)

    $View.ApplyRender.IsEnabled = $false
    $View.ApplyBitrate.IsEnabled = $false
    $View.ApplyColor.IsEnabled = $false
    try {
        $View.StagePath = Resolve-PcvrSettingsStage $View.StagePath
        $session = Get-Content -LiteralPath (Join-Path $View.StagePath 'session.json') -Raw | ConvertFrom-Json
        $resolution = $session.session_settings.video.transcoding_view_resolution
        $mode = $session.session_settings.video.bitrate.mode
        $hdr = $session.session_settings.video.encoder_config.hdr
        if ($hdr.force_hdr_srgb_correction -isnot [bool]) {
            throw 'The driver has no saved SDR color mode.'
        }
        $View.CurrentRender.Text = if ($resolution.variant -eq 'Absolute') {
            'Сохранено в драйвере · ' + $resolution.Absolute.width + ' px по ширине на глаз'
        } else {
            'Сохранено в драйвере · масштаб ' + $resolution.Scale
        }
        $View.CurrentBitrate.Text = if ($mode.variant -eq 'ConstantMbps') {
            'Сохранено в драйвере · ' + $mode.ConstantMbps + ' Мбит/с'
        } else {
            'Сохранено в драйвере · адаптивный битрейт'
        }
        $View.RenderPreset.SelectedValue = switch ($resolution.Absolute.width) {
            2688 { 'Detail' }
            2144 { 'Balanced' }
            1792 { 'Performance' }
            default { $null }
        }
        if ($resolution.variant -ne 'Absolute') { $View.RenderPreset.SelectedIndex = -1 }
        $View.Bitrate.Text = [string]$mode.ConstantMbps
        $View.InputColorMode.SelectedValue = if ($hdr.force_hdr_srgb_correction) { 'Linear' } else { 'Automatic' }
        $View.CurrentColor.Text = if ($hdr.force_hdr_srgb_correction) {
            'Сохранено в драйвере · линейный вход'
        } else {
            'Сохранено в драйвере · автоматическая обработка'
        }
        $View.ApplyRender.IsEnabled = $true
        $View.ApplyBitrate.IsEnabled = $true
        $View.ApplyColor.IsEnabled = -not $hdr.enable_hdr
        $View.Status.Text = 'Выбор вступит в силу после нажатия соответствующей кнопки.'
    } catch {
        $View.Status.Text = 'Не удалось прочитать настройки. Проверь каталог драйвера и нажми «Обновить».'
        Write-Verbose $_.Exception.Message
    }
}

function Set-PcvrSettingsSelection {
    param($View, [ValidateSet('Render', 'Bitrate', 'Color')][string]$Setting)

    $arguments = @{ StagePath = $View.StagePath; Action = 'ConfigureQuality'; ErrorAction = 'Stop' }
    if ($Setting -eq 'Render') {
        if (-not $View.RenderPreset.SelectedValue) {
            $View.Status.Text = 'Сначала выбери профиль рендера.'
            return
        }
        $arguments.RenderPreset = [string]$View.RenderPreset.SelectedValue
    } elseif ($Setting -eq 'Bitrate') {
        $bitrate = 0
        if (-not [int]::TryParse($View.Bitrate.Text, [ref]$bitrate) -or $bitrate -lt 10 -or $bitrate -gt 200) {
            $View.Status.Text = 'Битрейт должен быть целым числом от 10 до 200 Мбит/с.'
            return
        }
        $arguments.BitrateMbps = $bitrate
    } else {
        if (-not $View.InputColorMode.SelectedValue) {
            $View.Status.Text = 'Сначала выбери обработку цвета SDR.'
            return
        }
        $arguments.Action = 'ConfigureColor'
        $arguments.InputColorMode = [string]$View.InputColorMode.SelectedValue
    }
    try {
        $null = & (Join-Path $PSScriptRoot 'Manage-PcvrClients.ps1') @arguments
        Update-PcvrSettings $View
        $View.Status.Text = if ($Setting -eq 'Render') {
            'Рендер сохранён. Вручную закрой игру и SteamVR, затем запусти их снова для нового разрешения.'
        } elseif ($Setting -eq 'Bitrate') {
            'Битрейт сохранён для текущего сеанса. Оцени детализацию и плавность в той же сцене.'
        } else {
            'Цвет SDR сохранён для всех игр. Вернись в Desktop и снова выбери «Войти в PCVR».'
        }
    } catch {
        $View.Status.Text = 'Не удалось применить настройку. Запусти SteamVR с драйвером NERVEFRAME и повтори.'
        Write-Verbose $_.Exception.Message
    }
}

function New-PcvrSettingsView {
    param([string]$StagePath)

    $window = New-PcvrSettingsWindow
    $view = [pscustomobject]@{
        Window = $window
        StagePath = $StagePath
        RenderPreset = $window.FindName('RenderPreset')
        Bitrate = $window.FindName('Bitrate')
        CurrentRender = $window.FindName('CurrentRender')
        CurrentBitrate = $window.FindName('CurrentBitrate')
        CurrentColor = $window.FindName('CurrentColor')
        InputColorMode = $window.FindName('InputColorMode')
        ApplyRender = $window.FindName('ApplyRender')
        ApplyBitrate = $window.FindName('ApplyBitrate')
        ApplyColor = $window.FindName('ApplyColor')
        RefreshButton = $window.FindName('RefreshButton')
        Status = $window.FindName('Status')
    }
    $view.RenderPreset.ItemsSource = @(
        [pscustomobject]@{ Name = 'Detail'; Label = 'Высокая детализация · 2688 px на глаз' }
        [pscustomobject]@{ Name = 'Balanced'; Label = 'Баланс · 2144 px на глаз' }
        [pscustomobject]@{ Name = 'Performance'; Label = 'Сложные сцены · 1792 px на глаз' }
    )
    $view.Bitrate.ItemsSource = @('30', '60', '80', '100')
    $view.InputColorMode.ItemsSource = @(
        [pscustomobject]@{ Name = 'Automatic'; Label = 'Автоматически' }
        [pscustomobject]@{ Name = 'Linear'; Label = 'Линейный вход · совместимость DLSS' }
    )
    foreach ($element in @($window, $view.RefreshButton, $view.ApplyRender, $view.ApplyBitrate, $view.ApplyColor)) {
        $element.Tag = $view
    }
    $window.Add_Loaded({ param($sender, $eventArgs) Update-PcvrSettings $sender.Tag })
    $view.RefreshButton.Add_Click({ param($sender, $eventArgs) Update-PcvrSettings $sender.Tag })
    $view.ApplyRender.Add_Click({ param($sender, $eventArgs) Set-PcvrSettingsSelection $sender.Tag Render })
    $view.ApplyBitrate.Add_Click({ param($sender, $eventArgs) Set-PcvrSettingsSelection $sender.Tag Bitrate })
    $view.ApplyColor.Add_Click({ param($sender, $eventArgs) Set-PcvrSettingsSelection $sender.Tag Color })
    $view
}

if ($MyInvocation.InvocationName -ne '.') {
    $ErrorActionPreference = 'Stop'
    if ([Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') {
        throw 'Открой настройки командой pwsh -STA -File ./scripts/Open-PcvrSettings.ps1.'
    }
    $view = New-PcvrSettingsView $StagePath
    [void]$view.Window.ShowDialog()
}
