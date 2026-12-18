# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
# Exercise the public entry points with a fake process and adapter list.
# The isolated root contains no toolchain, ADB or actual executable.
$ErrorActionPreference = 'Stop'
$testRoot = [IO.Directory]::CreateTempSubdirectory('nerveframe-session-').FullName
function Assert-LanState($Condition,[string]$Label) {
    if (-not $Condition) { throw "Session test failed at $Label" }
}
try {
    $scripts = Join-Path $testRoot 'scripts'
    $local = Join-Path $testRoot '.local'
    $bin = Join-Path $testRoot 'artifacts/windows-host'
    $null = New-Item -ItemType Directory -Path $scripts,$local,$bin
    foreach ($name in 'Start-DesktopSession.ps1','Manage-LanPairing.ps1','Stop-DesktopSession.ps1') {
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot $name) -Destination $scripts
    }
    $binary = Join-Path $bin 'openstreamxr-host.exe'
    [IO.File]::WriteAllText($binary,'fake')
    # Mirror the portable layout. The executable and libraries below are
    # inert text. Their test-only digests come from the same temporary root.
    $mediaDir = Join-Path $testRoot 'media/bin'
    $manifestDir = Join-Path $testRoot 'third_party/ffmpeg'
    $null = New-Item -ItemType Directory -Path $mediaDir,$manifestDir
    $mediaExe = Join-Path $mediaDir 'ffmpeg.exe'
    [IO.File]::WriteAllText($mediaExe,'mock media tool')
    $hashes = @{}
    foreach ($i in 1..7) {
        $library = "codec-$i.dll"
        $file = Join-Path $mediaDir $library
        [IO.File]::WriteAllText($file,"mock library $i")
        $hashes[$library] = (Get-FileHash -LiteralPath $file).Hash.ToLowerInvariant()
    }
    $manifest = @{
        executableSha256=(Get-FileHash -LiteralPath $mediaExe).Hash.ToLowerInvariant()
        sharedBinaryHashes=$hashes
    }
    [IO.File]::WriteAllText((Join-Path $manifestDir 'provenance.json'), ($manifest | ConvertTo-Json))
    $fake = [pscustomobject]@{ Id=24242; Path=$binary; StartTime=[datetime]::Now; HasExited=$true; Arguments=@() }
    $fake | Add-Member -MemberType ScriptMethod -Name WaitForExit -Value { $this.HasExited=$true; return $true }
    function Get-Process($Id,$ErrorAction) {
        if ($Id -eq $fake.Id -and !$fake.HasExited) { $fake }
    }
    function Start-Process($FilePath,$ArgumentList,[switch]$PassThru,$WindowStyle,$RedirectStandardOutput,$RedirectStandardError,$WorkingDirectory) {
        Assert-LanState ($FilePath -eq $fake.Path -and $WindowStyle -eq 'Hidden') 'binary'
        $fake.HasExited=$false
        $fake.Arguments=$ArgumentList
        $fake
    }
    function Get-NetAdapter([switch]$Physical) { [pscustomobject]@{ ifIndex=12; Status='Up' } }
    function Get-NetIPAddress($AddressFamily,$AddressState) {
        [pscustomobject]@{ InterfaceIndex=12; IPAddress='192.168.50.123'; PrefixLength=24 }
        [pscustomobject]@{ InterfaceIndex=13; IPAddress='10.70.2.5'; PrefixLength=24 }
    }
    $start = Join-Path $scripts 'Start-DesktopSession.ps1'
    $manage = Join-Path $scripts 'Manage-LanPairing.ps1'
    $stop = Join-Path $scripts 'Stop-DesktopSession.ps1'
    function Assert-MediaRejected([string]$Label, [string]$Expected) {
        $message = ''
        try { $null = & $start -Lan }
        catch { $message = $_.Exception.Message }
        Assert-LanState ($message -like $Expected -and $fake.HasExited) $Label
    }
    $unknown = Join-Path $mediaDir 'extra.dll'
    [IO.File]::WriteAllText($unknown,'unknown library')
    Assert-MediaRejected 'unexpected DLL' 'Unrecognized FFmpeg library*'
    [IO.File]::Delete($unknown)
    [IO.File]::WriteAllText($file,'modified library')
    Assert-MediaRejected 'changed DLL' 'FFmpeg file verification failed*'
    [IO.File]::WriteAllText($file,"mock library $i")
    [IO.File]::WriteAllText($mediaExe,'unexpected executable')
    Assert-MediaRejected 'changed exe' 'FFmpeg file verification failed*'
    [IO.File]::WriteAllText($mediaExe,'mock media tool')
    $null = & $start -Lan -Control -GameLaunch
    $identity = Get-Content (Join-Path $local 'lan/host.json') -Raw | ConvertFrom-Json
    Assert-LanState ($identity.ip -eq '192.168.50.123' -and $identity.prefix -eq 24) 'physical NIC'
    Assert-LanState ($fake.Arguments -contains '--lan-dir' -and $fake.Arguments -notcontains '--duration') 'gateway arguments'
    Assert-LanState ($fake.Arguments -contains ('"{0}"' -f $mediaExe)) 'portable media path without ADB'
    $session = Get-Content (Join-Path $local 'lan/session.json') -Raw | ConvertFrom-Json
    $tokens = @($session.tokenHex,$session.controlTokenHex,$session.gameTokenHex,$session.gameReadyTokenHex)
    Assert-LanState (@($tokens|Where-Object {$_ -match '^[a-f0-9]{64}$'}|Select-Object -Unique).Count -eq 4) 'credentials'
    Assert-LanState (-not (& $manage).code) 'closed by default'
    $code = & $manage -Action Open
    Assert-LanState ($code.code -cmatch '^[0-9]{8}$' -and [datetimeoffset]$code.expiresUtc -gt [datetimeoffset]::UtcNow) 'temporary code'
    Assert-LanState ((& $manage -Action Status).code -ceq $code.code) 'status'
    [IO.File]::WriteAllText((Join-Path $local 'lan/trusted.key'),'a'*64)
    $closed = & $manage -Action Close
    Assert-LanState ($closed.trusted -and !$closed.code) 'cancel retains trust'
    $revoked = & $manage -Action Revoke
    Assert-LanState (!$revoked.trusted -and !$revoked.code) 'revoke'
    $null = & $stop
    Assert-LanState $fake.HasExited 'stop'
    $configured = Join-Path $testRoot 'Проверка FFmpeg'
    Copy-Item -LiteralPath $mediaDir -Destination $configured -Recurse
    $configuredExe = Join-Path $configured 'ffmpeg.exe'
    [IO.File]::WriteAllText((Join-Path $local 'media-tools.json'),(@{ffmpegExe=$configuredExe}|ConvertTo-Json))
    $null = & $start -Lan -LanAddress '192.168.50.123' -Codec hevc -Fps 30
    Assert-LanState ($fake.Arguments -contains ('"{0}"' -f $configuredExe)) 'configured media path wins'
    $identity2 = Get-Content (Join-Path $local 'lan/host.json') -Raw|ConvertFrom-Json
    $second = Get-Content (Join-Path $local 'lan/session.json') -Raw|ConvertFrom-Json
    Assert-LanState ($identity.id -ceq $identity2.id -and $session.tokenHex -cne $second.tokenHex) 'stable ID, rotated tokens'
    Assert-LanState (!$second.gameEndpoint -and !$second.controlEndpoint -and $second.codec -eq 'hevc' -and $second.frameRate -eq 30) 'view only'
    $null = & $stop
    Write-Output 'PASS LAN session lifecycle, no ADB, no capture or real network'
} finally {
    $absolute = [IO.Path]::GetFullPath($testRoot)
    if ([IO.Path]::GetDirectoryName($absolute) -eq [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetTempPath()) -and
        [IO.Path]::GetFileName($absolute).StartsWith('nerveframe-session-')) {
        Remove-Item -LiteralPath $absolute -Recurse -Force
    }
}
