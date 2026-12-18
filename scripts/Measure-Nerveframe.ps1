# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
# Pure offline analysis. Never launches, pairs, configures or controls a device.
[CmdletBinding(DefaultParameterSetName='Log')]
param(
    [Parameter(Mandatory, ParameterSetName='Log')][string]$LogPath,
    [Parameter(ParameterSetName='Log')][ValidateRange(1, [long]::MaxValue)][long]$Epoch,
    [Parameter(Mandatory, ParameterSetName='External')][string]$CsvPath,
    [Parameter(Mandatory, ParameterSetName='External')]
    [ValidateSet('InputToPhoton','MotionToPhoton','ColdStart','Recovery','DisplayedInterval',
                 'Capture','Encode','Network','Decode','Compositor')]
    [string]$Metric,
    [ValidateSet('PCVR','Desktop')][string]$Mode = 'PCVR',
    [string]$ConditionsPath,
    [string]$ReferencePath
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$invariant = [Globalization.CultureInfo]::InvariantCulture

function Measure-Distribution([double[]]$Values) {
    if (!$Values.Length) { return $null }
    [Array]::Sort($Values)
    $result = [ordered]@{ n=$Values.Length }
    foreach ($percent in 50,95,99,100) {
        $rank = [int][Math]::Ceiling($Values.Length * $percent / 100.0)
        $result["p$percent"] = [Math]::Round($Values[$rank-1], 6)
    }
    return $result
}

function Read-CounterHistory([string[]]$Lines) {
    # Old builds only emit sparse cumulative markers. Any attempt to get
    # per-frame quantiles, repeats, or true display FPS here would be invalid.
    $samples = 0
    $pattern = '^(\d\d-\d\d \d\d:\d\d:\d\d\.\d{3})\s+(\d+)\s+\d+\s+I\s+OpenStreamXRPCVR:\s+PCVR state=FOCUSED rendered=(\d+) decoded=(\d+) unique_stereo=(\d+) unmatched_pose=(\d+) submit_drops=(\d+)'
    foreach ($line in $Lines) {
        if ($line -match 'PCVR stream stopped|PCVR state=(?!FOCUSED)|OpenStreamXRPCVR:\s+OpenXR session state: (?!FOCUSED)') {
            throw 'Legacy log contains a break. Use a single continuous observation.'
        }
        if ($line -notmatch 'OpenStreamXRPCVR:\s+PCVR state=FOCUSED') { continue }
        if ($line -notmatch $pattern) { throw 'Malformed threadtime counter record.' }
        $stamp = [DateTime]::ParseExact("2000-$($Matches[1])",'yyyy-MM-dd HH:mm:ss.fff',$invariant)
        $row = [ordered]@{ time=$stamp; process=$Matches[2]; rendered=[long]$Matches[3]; decoded=[long]$Matches[4]
            unique=[long]$Matches[5]; unmatched=[long]$Matches[6]; submitDrops=[long]$Matches[7] }
        if (!$samples) {
            $first = $row
        } else {
            if ($row.process -ne $previous.process -or $row.time -le $previous.time) {
                throw 'Counter time discontinuity or process restart.'
            }
            foreach ($key in 'rendered','decoded','unique','unmatched','submitDrops') {
                if ($row[$key] -lt $previous[$key]) { throw "Counter reset: $key." }
            }
        }
        $previous = $row
        $samples++
    }
    if ($samples -lt 2) { throw 'No cadence or insufficient FOCUSED markers.' }
    $seconds = ($previous.time - $first.time).TotalSeconds
    $count = $previous.unique - $first.unique
    $rendered = $previous.rendered - $first.rendered
    if ($count -gt $rendered) { throw 'Invalid cumulative counters.' }
    return [ordered]@{
        metric='PCVR.LegacyCounters'; markers=$samples; durationSeconds=$seconds
        uniqueStereo=$count; uniqueStereoPerSecond=[Math]::Round($count/$seconds,3)
        submittedProjections=$rendered; submissionsWithoutFreshImage=($rendered - $count)
        decodedDelta=($previous.decoded - $first.decoded)
        unmatchedPoseDelta=($previous.unmatched - $first.unmatched)
        submitDropsDelta=($previous.submitDrops - $first.submitDrops)
        intervalMs=$null; reused=$null
    }
}

function Read-Cadence([string[]]$Lines) {
    $pcvr = $Mode -eq 'PCVR'
    $tag = if ($pcvr) { 'pcvr_cadence' } else { 'desktop_cadence' }
    $records = @($Lines | Where-Object { $_ -match "\b$tag\s" })
    if (!$records.Count) {
        if ($pcvr -and !$Epoch) { return Read-CounterHistory $Lines }
        throw "No $tag records."
    }
    $intervals = [System.Collections.Generic.List[double]]::new()
    $fresh = [System.Collections.Generic.List[double]]::new()
    $latches = [System.Collections.Generic.List[double]]::new()
    $kinds = [ordered]@{ F=0; R=0; S=0; X=0; B=0 }
    $between = 0L
    $duration = 0L
    $gaps = 0L
    $windows = 0
    $lastSeq = 0L
    $firstSeq = 0L
    $selected = $null
    $details = $null
    $process = $null
    foreach ($line in $records) {
        if ($line -notmatch '\bepoch=(\d+) seq=(\d+) ') { throw "Missing $tag epoch/seq." }
        $current = [long]$Matches[1]
        $seq = [long]$Matches[2]
        if ($Epoch -and $current -ne $Epoch) { continue }
        if ($line -match '^\d\d-\d\d [\d:.]+\s+(\d+)\s+\d+\s+') {
            if ($process -and $process -ne $Matches[1]) { throw 'Mixed processes.' }
            $process = $Matches[1]
        }
        if (!$windows) {
            $selected = $current
            $firstSeq = $seq
            # seq=1 starts just after the first fresh pair. Later observations
            # have no known left boundary for the first fresh-to-fresh gap.
            $hasAnchor = $seq -eq 1
        } elseif ($current -ne $selected) {
            throw "Multiple $tag epochs. Select one with -Epoch."
        } elseif ($seq -ne $lastSeq + 1) {
            throw "Missing or duplicate $tag window after $lastSeq."
        }
        if (!$current -or !$seq -or $line -notmatch '\braw_us=([^\s]+)') { throw "Invalid $tag record." }
        $raw = $Matches[1].Split(',')
        if ($pcvr) {
            if ($line -notmatch '\bpcvr_cadence rev=1 .*?period_ns=(\d+) predicted_gaps=(\d+) raw_us=\S+ room=(true|false) eye=(\d+x\d+) configured_codec=(\S+)') {
                throw 'Incomplete PCVR window or unknown revision.'
            }
            $period = [long]$Matches[1]
            $gaps += [long]$Matches[2]
            $room = $Matches[3] -eq 'true'
            $eye = $Matches[4]
            $codec = $Matches[5]
            if ($period -le 0) { throw 'Invalid predicted display period.' }
            if (!$windows) {
                $details = [ordered]@{ room=$room; eye=$eye; configuredCodec=$codec; predictedPeriodNs=$period }
            } elseif ($details.room -ne $room -or $details.eye -ne $eye -or
                $details.configuredCodec -ne $codec -or [Math]::Abs($details.predictedPeriodNs - $period) -ge 10000) {
                throw 'PCVR settings changed within an epoch.'
            }
        } else {
            if ($line -notmatch '\bintervals=(\d+).*?latches_per_sec=(-?\d+) ' -or [int]$Matches[1] -ne $raw.Count) {
                throw 'Incomplete desktop window.'
            }
            if ([int]$Matches[2] -ge 0) { $latches.Add([double]$Matches[2]) }
        }
        foreach ($sample in $raw) {
            if ($pcvr) {
                if ($sample -cnotmatch '^([FRBSX])(\d+)$') { throw 'Malformed PCVR sample.' }
                $kind = $Matches[1]
                $delta = [long]$Matches[2]
                $kinds[$kind]++
                $between += $delta
                if ($kind -eq 'F') {
                    if ($hasAnchor) { $fresh.Add($between / 1000.0) }
                    $hasAnchor = $true
                    $between = 0L
                }
            } else {
                if ($sample -notmatch '^\d+$') { throw 'Malformed desktop sample.' }
                $delta = [long]$sample
            }
            $duration += $delta
            $intervals.Add($delta / 1000.0)
        }
        $lastSeq = $seq
        $windows++
    }
    if (!$windows -or !$duration) { throw "No usable windows for the selected epoch." }
    $result = [ordered]@{
        metric=if ($pcvr) { 'PCVR.XrEndFrameReturnInterval' } else { 'Desktop.VisibleLoopInterval' }
        epoch=$selected; firstWindow=$firstSeq; lastWindow=$lastSeq; windows=$windows
        durationSeconds=($duration/1000000.0)
        intervalMs=Measure-Distribution $intervals.ToArray()
    }
    if ($pcvr) {
        $result.observed = $details
        $result.newStereo = $kinds.F
        $result.newStereoPerSecond = [Math]::Round($kinds.F / $result.durationSeconds, 3)
        $result.reused = $kinds.R
        $result.standby = $kinds.B
        $result.noProjection = $kinds.X
        $result.renderSuppressed = $kinds.S
        $result.predictedSlotGaps = $gaps
        $result.newStereoIntervalMs = Measure-Distribution $fresh.ToArray()
    } else {
        $result.windowLatchesPerSecond = Measure-Distribution $latches.ToArray()
    }
    return $result
}

function Read-External([string]$Path) {
    $values = [System.Collections.Generic.List[double]]::new()
    $frameTypes = [ordered]@{ real=0; synthetic=0; reused=0; unknown=0 }
    foreach ($row in Import-Csv -LiteralPath $Path) {
        if ($row.metric -ne $Metric -or $row.ms -notmatch '^\d+(\.\d+)?$') {
            throw 'CSV requires metric,ms columns with matching metric and unsigned decimal milliseconds.'
        }
        $ms = [double]::Parse($row.ms,$invariant)
        if (![double]::IsFinite($ms)) { throw 'Non-finite measurement.' }
        $values.Add($ms)
        if ($Metric -eq 'DisplayedInterval') {
            # Only an independently identified source can classify display
            # frames. Never infer synthetic or real from a short interval.
            $kind = if ($row.PSObject.Properties['frameType']) { $row.frameType } else { 'unknown' }
            if ($kind -notin $frameTypes.Keys) { throw 'Unexpected frameType.' }
            $frameTypes[$kind]++
        }
    }
    if (!$values.Count) { throw 'Empty external sample file.' }
    $result = [ordered]@{ metric="External.$Metric"; intervalMs=Measure-Distribution $values.ToArray() }
    if ($Metric -eq 'DisplayedInterval') { $result.frameTypes = $frameTypes }
    return $result
}

# The author records actual settings. A matching profile name alone is not
# sufficient to relate traces from two different headset/streamer pairs.
$fields = @('product','version','pc','headset','network','scene','renderResolution','streamResolution',
    'refreshHz','codec','bitrateMbps','quality','reprojection','warmupSeconds','durationSeconds',
    'instrument','uncertaintyMs','protocol')
function Assert-Conditions($Data) {
    foreach ($key in $fields) {
        if (!$Data.Contains($key) -or [string]::IsNullOrWhiteSpace($Data[$key]) -or
            $Data[$key] -is [array] -or $Data[$key] -is [System.Collections.IDictionary] -or
            $Data[$key] -match '^(unknown|pending|TBD|n/a|\?|неизвестно)$') {
            throw "Missing or unknown comparison condition: $key."
        }
    }
    foreach ($key in 'refreshHz','bitrateMbps','durationSeconds','uncertaintyMs','warmupSeconds') {
        if ($Data[$key] -notmatch '^\d+(\.\d+)?$' -or ($key -ne 'warmupSeconds' -and [double]$Data[$key] -le 0)) {
            throw "Invalid condition: $key."
        }
    }
    if (@($Data.Keys | Where-Object { $_ -notin $fields }).Count) { throw 'Unexpected conditions field.' }
}

function Compare-Samples($Trial, $Baseline) {
    if ($Baseline.schema -ne $Trial.schema -or $Trial.mode -ne $Baseline.mode -or
        $Trial.samples.metric -ne $Baseline.samples.metric -or !$Trial.samples.intervalMs -or
        !$Baseline.samples.intervalMs) { throw 'Incompatible measurements.' }
    if ($Trial.sourceSha256 -eq $Baseline.sourceSha256) { throw 'Identical source. Select independent observations.' }
    if (!$Baseline.conditions -or !$Trial.conditions) { throw 'Both observations require recorded conditions.' }
    Assert-Conditions $Baseline.conditions
    foreach ($key in $fields) {
        if ($key -in 'version','product') { continue }
        if ([string]$Trial.conditions[$key] -cne [string]$Baseline.conditions[$key]) {
            throw "Not comparable: $key differs."
        }
    }
    if ($Trial.samples.metric -notlike 'External.*') {
        if ($Trial.conditions.product -ne 'NERVEFRAME' -or $Baseline.conditions.product -ne 'NERVEFRAME') {
            throw 'Internal logs can only compare NERVEFRAME measurements.'
        }
        $a = $Trial.samples.durationSeconds
        $b = $Baseline.samples.durationSeconds
        if ([Math]::Abs($a - $b) -gt [Math]::Max(0.1, [Math]::Min($a,$b)*0.02)) {
            throw 'Not comparable: observed duration differs by more than 2% (minimum tolerance 0.1 s).'
        }
        if ($Trial.mode -eq 'PCVR') {
            $left = $Trial.samples.observed
            $right = $Baseline.samples.observed
            if ($left.room -ne $right.room -or $left.eye -ne $right.eye -or
                $left.configuredCodec -ne $right.configuredCodec -or
                [Math]::Abs($left.predictedPeriodNs - $right.predictedPeriodNs) -ge 10000) {
                throw 'Not comparable: different PCVR stream settings.'
            }
        }
    }
    $delta = [ordered]@{}
    foreach ($key in 'p50','p95','p99') {
        $delta[$key] = [Math]::Round($Trial.samples.intervalMs[$key] - $Baseline.samples.intervalMs[$key],6)
    }
    return [ordered]@{
        referenceProduct=$Baseline.conditions.product; referenceVersion=$Baseline.conditions.version
        referenceSha256=$Baseline.sourceSha256; referenceMs=$Baseline.samples.intervalMs
        trialMinusReferenceMs=$delta
        descriptiveOnly=$true
    }
}

$external = $PSCmdlet.ParameterSetName -eq 'External'
$source = if ($external) { $CsvPath } else { $LogPath }
$conditions = $null
if ($ConditionsPath) {
    $conditions = Get-Content -LiteralPath $ConditionsPath -Raw | ConvertFrom-Json -AsHashtable
    Assert-Conditions $conditions
    if (!$external -and $conditions.product -ne 'NERVEFRAME') { throw 'Use an external measurement for another product.' }
}
$hash = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash.ToLowerInvariant()
$samples = if ($external) {
    Read-External $source
} else {
    Read-Cadence @(Get-Content -LiteralPath $source)
}
if ($conditions -and $samples.metric -eq 'PCVR.XrEndFrameReturnInterval') {
    if ([Math]::Abs(1e9 / $samples.observed.predictedPeriodNs - [double]$conditions.refreshHz) -gt 0.5) {
        throw 'Reported refreshHz contradicts the observed PCVR period.'
    }
    if ($conditions.streamResolution -ne $samples.observed.eye) {
        throw 'Reported streamResolution differs from the observed per-eye PCVR resolution.'
    }
}
$report = [ordered]@{
    schema='nerveframe.measure.1'
    mode=$Mode
    sourceSha256=$hash
    conditions=$conditions
    samples=$samples
    # The internal records cannot distinguish synthetic GPU/runtime frames
    # or measure which frames have reached a physical panel.
    syntheticFrames=$null
    physicalDisplayDrops=$null
    comparison=$null
}
if ($samples.metric -eq 'External.DisplayedInterval' -and !$samples.frameTypes.unknown) {
    $report.syntheticFrames = $samples.frameTypes.synthetic
}
if ($ReferencePath) {
    $reference = Get-Content -LiteralPath $ReferencePath -Raw | ConvertFrom-Json -AsHashtable
    $report.comparison = Compare-Samples $report $reference
}
[pscustomobject]$report
