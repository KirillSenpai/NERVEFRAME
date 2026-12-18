# SPDX-License-Identifier: MIT OR Apache-2.0
# Run in PowerShell 7. Previews render the Rust draw list in WPF without opening a window.
[CmdletBinding()]
param([string]$ToolchainConfig, [string]$PreviewDirectory)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $ToolchainConfig) { $ToolchainConfig = Join-Path $root '.local/toolchain.json' }
$tc = Get-Content -LiteralPath $ToolchainConfig -Raw | ConvertFrom-Json
$start = [Diagnostics.ProcessStartInfo]::new()
$start.FileName = $tc.cargoExe
$start.UseShellExecute = $false
$start.WorkingDirectory = $root
$start.Environment['CARGO_HOME'] = $tc.cargoHome
$start.Environment['RUSTUP_HOME'] = $tc.rustupHome
$start.Environment['CARGO_TARGET_DIR'] = Join-Path $tc.workRoot 'build/openstreamxr/quest_ui_tests'
$start.Environment['PATH'] = @($tc.hostToolBin, (Split-Path $tc.cargoExe), $env:PATH) -join ';'
$start.Environment['CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER'] = $tc.hostRustLinker
if ($PreviewDirectory) {
    $out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($PreviewDirectory)
    $start.Environment['NERVEFRAME_UI_DIAGNOSTICS'] = $out
}
foreach ($argument in @('test','--offline','--locked','--target','x86_64-pc-windows-gnu','--manifest-path',(Join-Path $PSScriptRoot 'Cargo.toml'))) {
    $start.ArgumentList.Add($argument)
}
$cargo = [Diagnostics.Process]::Start($start)
try {
    $cargo.WaitForExit()
    if ($cargo.ExitCode -ne 0) { throw "Quest UI tests failed ($($cargo.ExitCode))" }
} finally { $cargo.Dispose() }
if (-not $PreviewDirectory) { return }

Add-Type -AssemblyName PresentationCore,PresentationFramework,WindowsBase
$font = [Windows.Media.Typeface]::new('Segoe UI')
$culture = [Globalization.CultureInfo]::GetCultureInfo('ru-RU')
$width = 1200
$height = 660
foreach ($page in 'search','hosts','code','forget','games','workspace','system') {
    $commands = Get-Content -LiteralPath (Join-Path $out "$page.json") -Raw | ConvertFrom-Json
    $visual = [Windows.Media.DrawingVisual]::new()
    $drawing = $visual.RenderOpen()
    try {
        foreach ($command in $commands) {
            $r,$g,$b,$a = $command.color
            $brush = [Windows.Media.SolidColorBrush]::new([Windows.Media.Color]::FromScRgb($a,$r,$g,$b))
            $brush.Freeze()
            if ($command.points) {
                $points = $command.points
                $shape = [Windows.Media.StreamGeometry]::new()
                $ctx = $shape.Open()
                try {
                    $ctx.BeginFigure([Windows.Point]::new($points[0][0],$points[0][1]),$true,$true)
                    foreach ($p in $points[1..3]) {
                        $ctx.LineTo([Windows.Point]::new($p[0],$p[1]),$false,$false)
                    }
                } finally { $ctx.Close() }
                $shape.Freeze()
                $drawing.DrawGeometry($brush, $null, $shape)
            } else {
                # Mimic the measured glyph advance constraint. Android uses its own font.
                $x,$y,$w,$h = $command.rect
                $label = [Windows.Media.FormattedText]::new($command.text, $culture,
                    [Windows.FlowDirection]::LeftToRight,$font,$command.size,$brush,1.0)
                if ($label.Width -gt $w) { $label.SetFontSize($command.size * $w / $label.Width) }
                $drawing.DrawText($label,[Windows.Point]::new($x + ($w - $label.Width) * $command.align,
                    $y + ($h - $label.Height) * 0.5))
            }
        }
    } finally { $drawing.Close() }
    $image = [Windows.Media.Imaging.RenderTargetBitmap]::new($width,$height,96,96,[Windows.Media.PixelFormats]::Pbgra32)
    $image.Render($visual)
    $encoder = [Windows.Media.Imaging.PngBitmapEncoder]::new()
    $encoder.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($image))
    $stream = [IO.File]::Create((Join-Path $out "$page.png"))
    try { $encoder.Save($stream) } finally { $stream.Dispose() }
}
Write-Output "Quest layout previews saved to $out. Synthetic data, Windows text metrics. Device acceptance is separate."
