# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
[CmdletBinding()]
param(
    [ValidateSet('Status','Activate','Restore')][string]$Action = 'Status',
    [string]$StagePath
)

$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$registryPath = Join-Path $env:LOCALAPPDATA 'openvr/openvrpaths.vrpath'
$localRoot = Join-Path $projectRoot '.local'
$statePath = Join-Path $localRoot 'openvr-driver-switch.json'
$driverName = 'alvr_server'
$utf8 = [Text.UTF8Encoding]::new($false)

function Get-BytesSha256([byte[]]$Bytes) {
    $sha = [Security.Cryptography.SHA256]::Create()
    try { [BitConverter]::ToString($sha.ComputeHash($Bytes)).Replace('-','').ToLowerInvariant() }
    finally { $sha.Dispose() }
}

function Read-Registry([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $data = $utf8.GetString($bytes).TrimStart([char]0xfeff) | ConvertFrom-Json -AsHashtable -Depth 32
    if ($data.runtime.Count -ne 1 -or -not [IO.Path]::IsPathFullyQualified($data.runtime[0])) {
        throw 'OpenVR must have one absolute runtime path.'
    }
    $drivers = @($data.external_drivers | Where-Object { $null -ne $_ })
    foreach ($path in $drivers) {
        if ($path -isnot [string] -or -not [IO.Path]::IsPathFullyQualified($path)) {
            throw 'OpenVR contains an invalid external driver path.'
        }
    }
    [pscustomobject]@{ Bytes = $bytes; Sha256 = Get-BytesSha256 $bytes; Data = $data; Drivers = $drivers }
}

function Read-DriverName([string]$Path) {
    $manifest = Join-Path $Path 'driver.vrdrivermanifest'
    if (Test-Path -LiteralPath $manifest -PathType Leaf) {
        (Get-Content -LiteralPath $manifest -Raw | ConvertFrom-Json).name
    }
}

function Assert-VrClosed {
    $vrNames = @('vrserver','vrmonitor','vrcompositor','vrstartup','vrdashboard','vrwebhelper',
        'ALVR Dashboard','alvr_dashboard','ALVR Launcher','alvr_launcher','ALVRLauncher')
    $running = @(Get-Process -Name $vrNames -ErrorAction SilentlyContinue)
    if ($running.Count) {
        throw ('Close SteamVR and ALVR Dashboard before changing registration. Running: ' +
            (($running.ProcessName | Sort-Object -Unique) -join ', '))
    }
}

function Confirm-LoopbackStage([string]$Path) {
    $artifactRoot = (Get-Item -LiteralPath (Join-Path $projectRoot 'artifacts/pcvr/windows-loopback')).FullName
    $root = (Get-Item -LiteralPath $Path).FullName
    if ((Split-Path -Parent $root) -ine $artifactRoot -or (Split-Path -Leaf $root) -cnotmatch '^driver-preview-[a-f0-9]{12}$') {
        throw 'Select a staged loopback driver under artifacts/pcvr/windows-loopback.'
    }
    $stage = Get-Content -LiteralPath (Join-Path $root 'stage-info.json') -Raw | ConvertFrom-Json -AsHashtable
    $pe = Get-Content -LiteralPath (Join-Path $artifactRoot 'pe-verification.json') -Raw | ConvertFrom-Json
    $patchPath = Join-Path $projectRoot 'third_party/patches/alvr-20.14.1-management-loopback.patch'
    $patchHash = (Get-FileHash -LiteralPath $patchPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($stage.managementBind -cne '127.0.0.1' -or $pe.managementBindAddress -cne '127.0.0.1' -or
        $pe.variant -cne 'loopback-management' -or $stage.managementPatchSha256 -cne $patchHash -or
        $pe.patchSha256 -cne $patchHash -or $stage.driverName -cne $driverName -or
        $stage.sourceRevision -cne 'a9f6542fa507a841f40ab4f3fcb531427cd02550' -or
        $stage.openvrRevision -cne '4c85abcb7f7f1f02adaf3812018c99fc593bc341' -or
        $pe.sha256 -cnotmatch '^[a-f0-9]{64}$' -or $pe.sha256 -cne $stage.files['bin/win64/driver_alvr_server.dll'] -or
        $pe.openvrApi.sha256 -cne $stage.files['bin/win64/openvr_api.dll'] -or
        (Split-Path -Leaf $root) -cne ('driver-preview-' + $pe.sha256.Substring(0,12)) -or
        (Read-DriverName $root) -cne $driverName) {
        throw 'The staged driver does not match the verified loopback build.'
    }
    foreach ($file in @('driver.vrdrivermanifest','bin/win64/driver_alvr_server.dll','bin/win64/openvr_api.dll')) {
        $digest = (Get-FileHash -LiteralPath (Join-Path $root $file) -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($digest -cne $stage.files[$file]) { throw "Stage hash mismatch for $file" }
    }
    $root
}

function Invoke-VrPathReg([string]$Exe, [string]$Candidate, [string[]]$Arguments, [int]$ExpectedExitCode = 0) {
    $info = [Diagnostics.ProcessStartInfo]::new($Exe)
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.Environment['VR_PATHREG_OVERRIDE'] = $Candidate
    foreach ($argument in $Arguments) { $info.ArgumentList.Add($argument) }
    $process = [Diagnostics.Process]::Start($info)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(10000)) {
            $process.Kill()
            throw "vrpathreg $($Arguments[0]) timed out."
        }
        if ($process.ExitCode -ne $ExpectedExitCode) {
            throw "vrpathreg $($Arguments[0]) exited with $($process.ExitCode). $($stderr.GetAwaiter().GetResult().Trim())"
        }
        $stdout.GetAwaiter().GetResult().Trim()
    } finally { $process.Dispose() }
}

function New-RegistrationCandidate($Original, [string]$Candidate, [string]$Stage, [string]$Previous) {
    $vrPathReg = (Get-Item -LiteralPath (Join-Path $Original.Data.runtime[0] 'bin/win64/vrpathreg.exe')).FullName
    $signature = Get-AuthenticodeSignature -LiteralPath $vrPathReg
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.GetNameInfo('SimpleName',$false) -cne 'Valve Corp.') {
        throw 'The installed vrpathreg.exe does not have a valid Valve signature.'
    }

    # Probe the override before allowing a command that writes the candidate.
    $probeLog = $Candidate + '.probe-log'
    $probe = $utf8.GetString($Original.Bytes).TrimStart([char]0xfeff) | ConvertFrom-Json -AsHashtable -Depth 32
    $probe.log = @($probeLog)
    [IO.File]::WriteAllText($Candidate, ($probe | ConvertTo-Json -Depth 32), $utf8)
    if ((Invoke-VrPathReg $vrPathReg $Candidate @('show')) -notmatch [regex]::Escape($probeLog)) {
        throw 'The installed vrpathreg.exe did not use the isolated registry file.'
    }
    [IO.File]::WriteAllBytes($Candidate, $Original.Bytes)

    if ($Previous) {
        $found = Invoke-VrPathReg $vrPathReg $Candidate @('finddriver',$driverName)
        if ($found -ine $Previous) { throw 'vrpathreg found a different previous driver.' }
        $null = Invoke-VrPathReg $vrPathReg $Candidate @('removedriver',$Previous)
    } else {
        $null = Invoke-VrPathReg $vrPathReg $Candidate @('finddriver',$driverName) 1
    }
    $null = Invoke-VrPathReg $vrPathReg $Candidate @('adddriver',$Stage)
    if ((Invoke-VrPathReg $vrPathReg $Candidate @('finddriver',$driverName)) -ine $Stage) {
        throw 'vrpathreg did not select the staged driver.'
    }

    $updated = Read-Registry $Candidate
    $expectedDrivers = @($Original.Drivers | Where-Object { $_ -ine $Previous }) + @($Stage)
    if (($updated.Drivers -join "`n") -cne ($expectedDrivers -join "`n")) {
        throw 'The candidate unexpectedly changes other external drivers.'
    }
    $oldKeys = @($Original.Data.Keys | Where-Object { $_ -cne 'external_drivers' } | Sort-Object -CaseSensitive)
    $newKeys = @($updated.Data.Keys | Where-Object { $_ -cne 'external_drivers' } | Sort-Object -CaseSensitive)
    if (($oldKeys -join "`n") -cne ($newKeys -join "`n")) { throw 'The candidate changes other OpenVR fields.' }
    foreach ($key in $oldKeys) {
        if ((ConvertTo-Json -InputObject $Original.Data[$key] -Depth 32 -Compress) -cne
            (ConvertTo-Json -InputObject $updated.Data[$key] -Depth 32 -Compress)) {
            throw "The candidate changes OpenVR field $key."
        }
    }
    $updated
}

function Publish-Registry([string]$Candidate, [string]$ExpectedCurrentSha256, [string]$ExpectedNewSha256) {
    Assert-VrClosed
    if ((Read-Registry $registryPath).Sha256 -cne $ExpectedCurrentSha256) {
        throw 'OpenVR registration changed during the operation. The registry was not replaced.'
    }
    [IO.File]::Replace($Candidate, $registryPath, [NullString]::Value)
    if ((Read-Registry $registryPath).Sha256 -cne $ExpectedNewSha256) {
        throw 'OpenVR registration changed after replacement. The recovery snapshot remains in .local.'
    }
}

if ($StagePath -and $Action -ne 'Activate') { throw '-StagePath is only used with -Action Activate.' }
if ($Action -eq 'Status') {
    $current = Read-Registry $registryPath
    $saved = if (Test-Path -LiteralPath $statePath -PathType Leaf) { Get-Content -LiteralPath $statePath -Raw | ConvertFrom-Json }
    [ordered]@{
        runtime = $current.Data.runtime[0]
        externalDrivers = @($current.Drivers | ForEach-Object { @{ name = Read-DriverName $_; path = $_ } })
        recoveryState = if (-not $saved) { 'none' } elseif ($current.Sha256 -ceq $saved.activeSha256) { 'active' }
            elseif ($current.Sha256 -ceq $saved.originalSha256) { 'original' } else { 'changed' }
    } | ConvertTo-Json -Depth 4
    return
}

if ($env:VR_PATHREG_OVERRIDE) { throw 'Clear VR_PATHREG_OVERRIDE before changing the active OpenVR registration.' }
Assert-VrClosed
New-Item -ItemType Directory -Path $localRoot -Force | Out-Null
$lock = [IO.File]::Open((Join-Path $localRoot 'openvr-driver-switch.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
$operationId = [guid]::NewGuid().ToString('N')
$candidate = Join-Path (Split-Path -Parent $registryPath) ("openstreamxr-$operationId.vrpath")
$temporaryState = Join-Path $localRoot ("openvr-driver-switch-$operationId.json")
try {
    $current = Read-Registry $registryPath
    if ($Action -eq 'Activate') {
        if (-not $StagePath) { throw 'Provide -StagePath for -Action Activate.' }
        $stage = Confirm-LoopbackStage $StagePath
        if (Test-Path -LiteralPath $statePath) { throw 'A recovery snapshot already exists. Run -Action Restore first.' }
        $alvrPaths = @($current.Drivers | Where-Object { (Read-DriverName $_) -ceq $driverName })
        if ($alvrPaths.Count -gt 1 -or $stage -iin $current.Drivers) {
            throw 'OpenVR has duplicate or untracked staged registration. Inspect the current driver paths.'
        }
        $previous = if ($alvrPaths.Count) { $alvrPaths[0] }
        $updated = New-RegistrationCandidate $current $candidate $stage $previous
        [ordered]@{
            originalSha256 = $current.Sha256; activeSha256 = $updated.Sha256
            previousAlvrPath = $previous; stagePath = $stage
            originalBytes = [Convert]::ToBase64String($current.Bytes)
        } | ConvertTo-Json | Set-Content -LiteralPath $temporaryState -Encoding utf8
        [IO.File]::Move($temporaryState, $statePath)
        Publish-Registry $candidate $current.Sha256 $updated.Sha256
        Write-Output 'OpenStreamXR preview is registered. Use -Action Restore to recover the previous registration.'
    } else {
        if (-not (Test-Path -LiteralPath $statePath -PathType Leaf)) {
            Write-Output 'There is no OpenStreamXR registration snapshot to restore.'
            return
        }
        $saved = Get-Content -LiteralPath $statePath -Raw | ConvertFrom-Json
        if ($current.Sha256 -cne $saved.originalSha256) {
            if ($current.Sha256 -cne $saved.activeSha256) {
                throw 'OpenVR registration changed after activation. Inspect it before restoring the saved snapshot.'
            }
            $original = [Convert]::FromBase64String($saved.originalBytes)
            if ((Get-BytesSha256 $original) -cne $saved.originalSha256) { throw 'Recovery snapshot hash mismatch.' }
            [IO.File]::WriteAllBytes($candidate, $original)
            Publish-Registry $candidate $current.Sha256 $saved.originalSha256
        }
        [IO.File]::Delete($statePath)
        Write-Output 'Previous OpenVR registration restored.'
    }
} finally {
    try { [IO.File]::Delete($candidate); [IO.File]::Delete($temporaryState) }
    finally { $lock.Dispose() }
}
