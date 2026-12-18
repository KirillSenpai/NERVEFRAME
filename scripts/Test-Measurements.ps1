# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
# Offline synthetic fixtures only. No device or active application is needed.
[CmdletBinding()]
param([switch]$WithNative)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$measure = Join-Path $PSScriptRoot 'Measure-Nerveframe.ps1'
$log = [IO.Path]::GetTempFileName()
$config = [IO.Path]::GetTempFileName()
$report = [IO.Path]::GetTempFileName()
$script:cases = 0

function Confirm([bool]$Check, [string]$Case) {
    if (!$Check) { throw "Failed: $Case" }
    $script:cases++
}
function Confirm-Rejection([scriptblock]$Run, [string]$Expected) {
    try { & $Run | Out-Null }
    catch {
        if ($_.Exception.Message -notmatch $Expected) { throw }
        $script:cases++
        return
    }
    throw "Expected an error matching $Expected"
}

try {
    $pcvr = 'pcvr_cadence rev=1 epoch=2 seq=1 period_ns=10000000 predicted_gaps=3 raw_us=F10000,R10000,F20000,S5000,X15000,B20000,F30000 room=false eye=1800x1900 configured_codec=AV1'
    $window2 = 'pcvr_cadence rev=1 epoch=2 seq=2 period_ns=10000000 predicted_gaps=2 raw_us=R10000,F20000,F30000 room=false eye=1800x1900 configured_codec=AV1'
    @($pcvr,$window2) | Set-Content -LiteralPath $log
    $s = (& $measure -LogPath $log).samples
    Confirm ($s.newStereo -eq 5 -and $s.reused -eq 2 -and $s.noProjection -eq 1 -and $s.standby -eq 1 -and $s.renderSuppressed -eq 1 -and $s.predictedSlotGaps -eq 5) 'Independent PCVR categories'
    Confirm ($s.intervalMs.n -eq 10 -and $s.intervalMs.p50 -eq 15 -and $s.intervalMs.p95 -eq 30 -and $s.intervalMs.p99 -eq 30) 'Nearest rank over raw data'
    Confirm ($s.newStereoIntervalMs.n -eq 5 -and $s.newStereoIntervalMs.p99 -eq 70 -and $s.newStereoIntervalMs.p50 -eq 30) 'Fresh intervals span intervening events'
    $window2 | Set-Content -LiteralPath $log
    Confirm ((& $measure -LogPath $log).samples.newStereoIntervalMs.n -eq 1) 'No invented first interval'
    @($pcvr, $window2.Replace('seq=2','seq=3')) | Set-Content -LiteralPath $log
    Confirm-Rejection { & $measure -LogPath $log } 'Missing or duplicate'
    @($pcvr, $window2.Replace('epoch=2','epoch=3')) | Set-Content -LiteralPath $log
    Confirm-Rejection { & $measure -LogPath $log } 'Multiple'
    Confirm ((& $measure -LogPath $log -Epoch 3).samples.intervalMs.n -eq 3) 'Single epoch selection'
    @($pcvr,$window2.Replace('room=false','room=true')) | Set-Content -LiteralPath $log
    Confirm-Rejection { & $measure -LogPath $log } 'settings changed'
    $pcvr.Replace('F10000','D10000') | Set-Content -LiteralPath $log
    Confirm-Rejection { & $measure -LogPath $log } 'Malformed'
    $desk = 'desktop_cadence sample_ms=1000 intervals=3 xr_p50_us=200000 xr_p95_us=700000 xr_p99_us=700000 latches_per_sec=-1 epoch=3 seq=1 raw_us=100000,700000,200000'
    $desk | Set-Content -LiteralPath $log
    $s = (& $measure -LogPath $log -Mode Desktop).samples
    Confirm ($s.intervalMs.p50 -eq 200 -and $s.intervalMs.p99 -eq 700 -and $null -eq $s.windowLatchesPerSecond) 'Desktop without latch evidence'
    $desk.Replace('intervals=3','intervals=4') | Set-Content -LiteralPath $log
    Confirm-Rejection { & $measure -Mode Desktop -LogPath $log } 'Incomplete'
    $history = '12-01 10:00:00.001 100 101 I OpenStreamXRPCVR: PCVR state=FOCUSED rendered=10 decoded=10 unique_stereo=9 unmatched_pose=0 submit_drops=0 should_render=true'
    $end = $history.Replace('00.001','02.001').Replace('=10 ','=20 ').Replace('=9 ','=17 ')
    @($history,$end) | Set-Content -LiteralPath $log
    $s = (& $measure -LogPath $log).samples
    Confirm ($s.uniqueStereoPerSecond -eq 4 -and $s.submissionsWithoutFreshImage -eq 2 -and $null -eq $s.reused -and $null -eq $s.intervalMs) 'No invented quantiles or reused frames'
    @($history,$end.Replace('=17 ','=1 ')) | Set-Content -LiteralPath $log
    Confirm-Rejection { & $measure -LogPath $log } 'reset'
    $conditions = [ordered]@{
        product='Fixture'; version='1'; pc='A'; headset='test'; network='LAN'; scene='alphabet'
        renderResolution='1800x1900'; streamResolution='1800x1900'; refreshHz=100; codec='AV1'
        bitrateMbps=60; quality='Q'; reprojection='off'; warmupSeconds=0; durationSeconds=30
        instrument='synthetic'; uncertaintyMs=1; protocol='fixture'
    }
    $conditions | ConvertTo-Json | Set-Content -LiteralPath $config
    $external = @{ CsvPath=$log; Metric='MotionToPhoton'; ConditionsPath=$config }
    'metric,ms','MotionToPhoton,24','MotionToPhoton,30' | Set-Content -LiteralPath $log
    & $measure @external | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $report
    Confirm-Rejection { & $measure @external -ReferencePath $report } 'Identical source'
    'metric,ms','MotionToPhoton,20','MotionToPhoton,33' | Set-Content -LiteralPath $log
    $result = & $measure @external -ReferencePath $report
    Confirm ($result.comparison.trialMinusReferenceMs.p50 -eq -4 -and $result.comparison.trialMinusReferenceMs.p99 -eq 3 -and $result.comparison.descriptiveOnly) 'Matched conditions report mixed changes'
    $conditions.quality = 'lower'
    $conditions | ConvertTo-Json | Set-Content -LiteralPath $config
    Confirm-Rejection { & $measure @external -ReferencePath $report } 'quality differs'
    $conditions.quality = 'Q'
    $conditions.product = 'NERVEFRAME'
    $conditions | ConvertTo-Json | Set-Content -LiteralPath $config
    $pcvr | Set-Content -LiteralPath $log
    Confirm-Rejection { & $measure -LogPath $log -ConditionsPath $config -ReferencePath $report } 'Incompatible measurements'
    & $measure -LogPath $log -ConditionsPath $config | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $report
    $pcvr.Replace('room=false','room=true') | Set-Content -LiteralPath $log
    Confirm-Rejection { & $measure -LogPath $log -ConditionsPath $config -ReferencePath $report } 'stream settings'
    $pcvr.Replace('R10000','R9000') | Set-Content -LiteralPath $log
    $internal = & $measure -LogPath $log -ConditionsPath $config -ReferencePath $report
    Confirm ($internal.comparison.referenceMs.n -eq 7 -and $internal.comparison.trialMinusReferenceMs.p99 -eq 0) 'Compatible internal logs'
    $pcvr.Replace('R10000','R250000') | Set-Content -LiteralPath $log
    Confirm-Rejection { & $measure -LogPath $log -ConditionsPath $config -ReferencePath $report } 'observed duration'
    $pcvr | Set-Content -LiteralPath $log
    $conditions.refreshHz=90
    $conditions | ConvertTo-Json | Set-Content -LiteralPath $config
    Confirm-Rejection { & $measure -LogPath $log -ConditionsPath $config } 'refreshHz contradicts'
    $conditions.refreshHz=100
    $conditions.streamResolution='1800x1700'
    $conditions | ConvertTo-Json | Set-Content -LiteralPath $config
    Confirm-Rejection { & $measure -LogPath $log -ConditionsPath $config } 'streamResolution differs'
    $conditions.headset='unknown'
    $conditions | ConvertTo-Json | Set-Content -LiteralPath $config
    Confirm-Rejection { & $measure -LogPath $log -ConditionsPath $config } 'unknown comparison'
    'metric,ms,frameType','DisplayedInterval,10,real','DisplayedInterval,10,synthetic','DisplayedInterval,10,reused' | Set-Content -LiteralPath $log
    $data = & $measure -CsvPath $log -Metric DisplayedInterval
    Confirm ($data.syntheticFrames -eq 1 -and $data.samples.frameTypes.real -eq 1 -and $data.samples.frameTypes.reused -eq 1) 'Independent display labels'
    'metric,ms','DisplayedInterval,11.1' | Set-Content -LiteralPath $log
    $data = & $measure -CsvPath $log -Metric DisplayedInterval
    Confirm ($null -eq $data.syntheticFrames -and $data.samples.frameTypes.unknown -eq 1) 'Unclassified display samples'
    $desk | Set-Content -LiteralPath $log
    $conditions.headset='test'
    $conditions | ConvertTo-Json | Set-Content -LiteralPath $config
    & $measure -Mode Desktop -LogPath $log -ConditionsPath $config | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $report
    $desk.Replace('700000,200000','650000,250000') | Set-Content -LiteralPath $log
    $internal = & $measure -Mode Desktop -LogPath $log -ConditionsPath $config -ReferencePath $report
    Confirm ($internal.comparison.trialMinusReferenceMs.p50 -eq 50 -and $internal.comparison.trialMinusReferenceMs.p99 -eq -50) 'Compatible desktop logs'
    Write-Output "NERVEFRAME measurement tests passed: $script:cases"
} finally {
    Remove-Item -LiteralPath $log,$config,$report
}

if ($WithNative) {
    $root = Split-Path -Parent $PSScriptRoot
    $toolchain = Get-Content -LiteralPath (Join-Path $root '.local/toolchain.json') -Raw | ConvertFrom-Json
    $folder = Join-Path $root 'artifacts/measurements'
    New-Item -ItemType Directory -Force -Path $folder | Out-Null
    $tests = Join-Path $folder 'cadence-tests.exe'
    $module = Join-Path $root 'crates/quest-pcvr/src/cadence.rs'
    $originalPath = $env:PATH
    $originalRustup = $env:RUSTUP_HOME
    try {
        $env:RUSTUP_HOME = $toolchain.rustupHome
        $env:PATH = @($toolchain.hostToolBin, (Split-Path $toolchain.rustcExe), $env:PATH) -join ';'
        & $toolchain.rustcExe --edition=2024 --test $module -C "linker=$($toolchain.hostRustLinker)" -o $tests
        if ($LASTEXITCODE) { throw 'Cadence unit test compilation failed.' }
        & $tests
        if ($LASTEXITCODE) { throw 'Cadence unit test failure.' }
    } finally {
        $env:RUSTUP_HOME = $originalRustup
        $env:PATH = $originalPath
    }
}
