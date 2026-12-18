[CmdletBinding()]
param()
$ErrorActionPreference='Stop'
$projectRoot=Split-Path -Parent $PSScriptRoot
$metadataPath=Join-Path $projectRoot '.local/desktop-host.json'
if(-not (Test-Path -LiteralPath $metadataPath)){Write-Output 'No recorded desktop session.';return}
$session=Get-Content -LiteralPath $metadataPath -Raw | ConvertFrom-Json
$expectedExe=Join-Path $projectRoot 'artifacts/windows-host/openstreamxr-host.exe'
$process=Get-Process -Id $session.processId -ErrorAction SilentlyContinue
if($process){
    if($process.Path-ne$expectedExe){throw 'Recorded process ID belongs to another executable; leaving it running.'}
    if($session.processStartedAtUtc){
        $recordedStart=[DateTime]$session.processStartedAtUtc
        if($process.StartTime.ToUniversalTime().Ticks -ne $recordedStart.ToUniversalTime().Ticks){throw 'Recorded process ID was reused; leaving it running.'}
    }
    if ($session.stopFile) {
        $stopFile = [IO.Path]::GetFullPath([string]$session.stopFile)
        $expectedDirectory = [IO.Path]::GetFullPath((Join-Path $projectRoot '.local'))
        if ([IO.Path]::GetDirectoryName($stopFile) -ne $expectedDirectory -or [IO.Path]::GetFileName($stopFile) -notmatch '^desktop-host-\d{8}T\d{9}Z\.stop$') { throw 'Unexpected stop request path.' }
        [IO.File]::WriteAllText($stopFile,'stop')
    } else {
        $process.Kill($true)
    }
    if(-not $process.WaitForExit(5000)){throw 'Host did not confirm shutdown. Inspect its log and close Desktop Preview to release input.'}
}
if ($session.transport -eq 'lan') {
    $session.status='stopped'
    $session | ConvertTo-Json | Set-Content -LiteralPath $metadataPath -Encoding utf8
    Write-Output 'NERVEFRAME LAN stopped.'
    return
}
$config=Get-Content -LiteralPath (Join-Path $projectRoot '.local/toolchain.json') -Raw | ConvertFrom-Json
& $config.adbExe -s $session.deviceSerial reverse --remove "tcp:$($session.port)" 2>$null
$removed = $LASTEXITCODE -eq 0
foreach ($port in @($session.controlPort, $session.gamePort)) {
    if ($port) {
        & $config.adbExe -s $session.deviceSerial reverse --remove "tcp:$port" 2>$null
        $removed = $removed -and ($LASTEXITCODE -eq 0)
    }
}
if($removed){Write-Output 'Own desktop host stopped; its ADB tunnels were removed.'}
else{Write-Output 'Own desktop host stopped. The ADB tunnel removal was not confirmed; device may be offline.'}
$session.status='stopped'
$session | ConvertTo-Json | Set-Content -LiteralPath $metadataPath -Encoding utf8
