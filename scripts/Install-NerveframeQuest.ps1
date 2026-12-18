# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
# Installs a prebuilt NERVEFRAME APK. No SDK build tools, signing keys or repository needed.
[CmdletBinding(SupportsShouldProcess, DefaultParameterSetName='Install')]
param(
    [Parameter(ParameterSetName='Install', Position=0)][string]$ApkPath,
    [Parameter(ParameterSetName='Install')][string]$ExpectedSha256,
    [Parameter(ParameterSetName='Install')][string]$DeviceSerial,
    [Parameter(ParameterSetName='Install')][switch]$VerifyOnly,
    [Parameter(Mandatory, ParameterSetName='Devices')][switch]$ListDevices,
    [string]$AdbPath
)

function Resolve-QuestAdb([string]$Path) {
    if ($Path) {
        $exe = Get-Item -LiteralPath $Path -ErrorAction Stop
        if ($exe.PSIsContainer -or $exe.Name -ine 'adb.exe') { throw 'Укажите путь к adb.exe из Android SDK Platform-Tools.' }
        return $exe.FullName
    }
    foreach ($sdk in $env:ANDROID_HOME, $env:ANDROID_SDK_ROOT, "$env:LOCALAPPDATA\Android\Sdk") {
        if (!$sdk) { continue }
        $candidate = Join-Path $sdk 'platform-tools\adb.exe'
        if ([IO.File]::Exists($candidate)) { return $candidate }
    }
    $program = Get-Command adb.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($program) { return $program.Source }
    throw 'ADB не найден. Распакуйте официальные Platform-Tools для Windows и укажите -AdbPath с путём к adb.exe. https://developer.android.com/tools/releases/platform-tools'
}

function Invoke-QuestAdb([string]$Exe, [string[]]$Arguments) {
    $start = [Diagnostics.ProcessStartInfo]::new($Exe)
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    foreach ($part in $Arguments) { $start.ArgumentList.Add($part) }
    $process = [Diagnostics.Process]::new()
    $process.StartInfo = $start
    try {
        $null = $process.Start()
        $out = $process.StandardOutput.ReadToEndAsync()
        $err = $process.StandardError.ReadToEndAsync()
        $timeout = if ($Arguments -contains 'install') { 120000 } else { 20000 }
        if (!$process.WaitForExit($timeout)) {
            # Never terminate an ADB server started by this client.
            $process.Kill()
            throw 'Время ожидания ADB истекло. Проверьте гарнитуру и установленную версию перед повтором.'
        }
        $result = $out.GetAwaiter().GetResult().Trim()
        $errorText = $err.GetAwaiter().GetResult().Trim()
        if ($process.ExitCode -ne 0 -or $result -match '(?m)^Failure\b') {
            if ("$result $errorText" -match 'UPDATE_INCOMPATIBLE|SIGNATURE_MISMATCH') {
                throw 'Подпись установленного приложения отличается. Нужна сборка, подписанная тем же ключом. Удаление данных отключено.'
            }
            throw "Ошибка ADB. $result $errorText"
        }
        return $result
    } finally { $process.Dispose() }
}

# Read only the typed attributes on the root of the binary Android manifest
# emitted by Build-Android.ps1. Never guess versionCode from the filename.
function Read-QuestManifest([IO.Stream]$Stream) {
    $archive = [IO.Compression.ZipArchive]::new($Stream, [IO.Compression.ZipArchiveMode]::Read, $true)
    try {
        $entries = @($archive.Entries | Where-Object FullName -CEQ 'AndroidManifest.xml')
        if ($entries.Count -ne 1 -or $entries[0].Length -lt 8 -or $entries[0].Length -gt 1MB) {
            throw 'Некорректный манифест APK.'
        }
        if (!$archive.GetEntry('lib/arm64-v8a/libopenstreamxr_smoke.so') -or
            !$archive.GetEntry('lib/arm64-v8a/libopenxr_loader.so')) { throw 'Не найдены ARM64-библиотеки NERVEFRAME.' }
        $reader = [IO.BinaryReader]::new($entries[0].Open())
        try { $bytes = $reader.ReadBytes([int]$entries[0].Length) } finally { $reader.Dispose() }
    } finally { $archive.Dispose() }

    function Read-NfU16([int]$at) { [BitConverter]::ToUInt16($bytes, $at) }
    function Read-NfU32([int]$at) { [BitConverter]::ToUInt32($bytes, $at) }
    function Read-NfText([long]$index) {
        if ($index -ge $strings) { throw 'Неверный индекс строки в APK.' }
        $offset = $data + (Read-NfU32 ($table + 4 * $index))
        if ($utf8) {
            # Length in UTF-16 units, then the length in bytes, both variable-size.
            $offset += 1 + [int](($bytes[$offset] -band 128) -ne 0)
            $length = [int]$bytes[$offset]
            $offset++
            if ($length -ge 128) { $length = (($length -band 127) * 256) + $bytes[$offset]; $offset++ }
            $encoding = [Text.Encoding]::UTF8
        } else {
            $length = 2 * (Read-NfU16 $offset)
            $offset += 2
            $encoding = [Text.Encoding]::Unicode
        }
        if ($offset + $length -gt $poolEnd -or $length -gt 4096) { throw 'Неверная длина строки в APK.' }
        $encoding.GetString($bytes, $offset, $length)
    }

    if ((Read-NfU16 0) -ne 3 -or (Read-NfU32 4) -ne $bytes.Length) { throw 'Неверный формат манифеста APK.' }
    $strings = 0
    $at = Read-NfU16 2
    while ($at -ge 8 -and $at + 8 -le $bytes.Length) {
        $type = Read-NfU16 $at
        $header = Read-NfU16 ($at + 2)
        $end = $at + (Read-NfU32 ($at + 4))
        if ($header -lt 8 -or $at + $header -gt $end -or $end -gt $bytes.Length) { throw 'Манифест APK повреждён.' }
        if ($type -eq 1) {
            $strings = Read-NfU32 ($at + 8)
            $utf8 = ((Read-NfU32 ($at + 16)) -band 256) -ne 0
            $table = $at + $header
            $data = $at + (Read-NfU32 ($at + 20))
            $poolEnd = $end
            if ($header -lt 28 -or $table + 4L * $strings -gt $data -or $data -gt $end) { throw 'Неверная таблица строк APK.' }
        } elseif ($type -eq 0x102) {
            $ext = $at + $header
            if ((Read-NfText (Read-NfU32 ($ext + 4))) -cne 'manifest') { break }
            $attributes = $ext + (Read-NfU16 ($ext + 8))
            $size = Read-NfU16 ($ext + 10)
            $count = Read-NfU16 ($ext + 12)
            if ($size -lt 20 -or $attributes + $size * $count -gt $end) { break }
            $identity = @{}
            for ($n = 0; $n -lt $count; $n++) {
                $item = $attributes + $n * $size
                $name = Read-NfText (Read-NfU32 ($item + 4))
                if ($name -cnotin 'package','versionName','versionCode','versionCodeMajor') { continue }
                $namespace = Read-NfU32 $item
                if ($name -ceq 'package') {
                    if ($namespace -ne [uint32]::MaxValue) { throw 'Неожиданный атрибут package.' }
                } elseif ((Read-NfText $namespace) -cne 'http://schemas.android.com/apk/res/android') {
                    throw 'Неожиданный атрибут версии.'
                }
                $value = Read-NfU32 ($item + 16)
                if ($name -in 'package','versionName') {
                    if ($bytes[$item + 15] -ne 3) { throw 'Ожидался текстовый атрибут APK.' }
                    $value = Read-NfText $value
                } elseif ($bytes[$item + 15] -notin 16,17) { throw 'Ожидался числовой код версии.' }
                $identity.Add($name, $value)
            }
            if ($identity['package'] -cne 'org.openstreamxr.desktop' -or
                $identity['versionName'] -cnotmatch '^[A-Za-z0-9._+-]{1,80}$' -or
                !$identity['versionCode'] -or $identity['versionCodeMajor']) { break }
            return $identity
        }
        $at = $end
    }
    throw 'Нужен единый APK NERVEFRAME с идентификатором org.openstreamxr.desktop.'
}

function Get-QuestDevices([string]$Exe) {
    $output = Invoke-QuestAdb $Exe @('devices','-l')
    foreach ($line in ($output -split '\r?\n')) {
        if ($line -match '^(\S+)\s+(device|unauthorized|offline)\b(.*)$') {
            $serial = $Matches[1]
            $state = $Matches[2]
            $model = if ($Matches[3] -match '\bmodel:(\S+)') { $Matches[1] } else { '' }
            [pscustomobject]@{ DeviceSerial=$serial; State=$state; Model=$model }
        }
    }
}

function Invoke-NerveframeInstall {
    [CmdletBinding(SupportsShouldProcess)]
    param([string]$ApkPath, [string]$ExpectedSha256, [string]$DeviceSerial, [string]$AdbPath, [switch]$VerifyOnly)
    Set-StrictMode -Version Latest
    $ErrorActionPreference = 'Stop'
    if (!$ApkPath) { throw 'Укажите -ApkPath и путь к готовому APK NERVEFRAME.' }
    $apk = Get-Item -LiteralPath $ApkPath
    if ($apk.PSIsContainer -or $apk.Extension -ine '.apk') { throw 'Укажите файл .apk.' }
    if (!$ExpectedSha256) {
        $sidecar = "$($apk.FullName).sha256"
        if (![IO.File]::Exists($sidecar)) { throw 'Нет файла .apk.sha256. Укажите -ExpectedSha256 из проверенного источника.' }
        $line = [IO.File]::ReadAllText($sidecar).Trim()
        if ($line -notmatch '\A([0-9a-f]{64})(?:[ \t]+\*?([^\r\n]+))?\z' -or
            ($Matches[2] -and $Matches[2] -cne $apk.Name)) { throw 'Неверная контрольная сумма или имя в .apk.sha256.' }
        $ExpectedSha256 = $Matches[1]
    }
    if ($ExpectedSha256 -notmatch '\A[0-9a-f]{64}\z') { throw 'Нужны ровно 64 шестнадцатеричные цифры SHA-256.' }
    # Keep one read-only handle open through the update on Windows.
    $stream = [IO.File]::Open($apk.FullName, 'Open', 'Read', 'Read')
    try {
        $hash = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($hash -ine $ExpectedSha256) { throw 'SHA-256 не совпадает. Получите APK и контрольную сумму из доверенного источника.' }
        $stream.Position = 0
        $id = Read-QuestManifest $stream
        $package = $id.package
        $version = $id.versionName
        $code = $id.versionCode
        if ($VerifyOnly) { return [pscustomobject]@{ Package=$package; Version=$version; VersionCode=$code; SHA256=$hash } }

        $adb = Resolve-QuestAdb $AdbPath
        $devices = @(Get-QuestDevices $adb)
        if ($DeviceSerial) { $devices = @($devices | Where-Object DeviceSerial -CEQ $DeviceSerial) }
        if ($devices.Count -ne 1) { throw 'Нужно одно устройство. Подключите Quest по USB, проверьте -ListDevices и укажите -DeviceSerial.' }
        if ($devices[0].State -eq 'unauthorized') { throw 'Разрешите USB-отладку в шлеме для этого компьютера.' }
        if ($devices[0].State -ne 'device') { throw 'Quest находится в состоянии offline. Проверьте кабель и разбудите шлем.' }
        $target = @('-s', $devices[0].DeviceSerial)
        $model = Invoke-QuestAdb $adb ($target + @('shell','getprop','ro.product.model'))
        if ($model -notmatch '^(Meta )?Quest 3S?$') { throw 'Ожидается Meta Quest 3 или Quest 3S.' }
        $abis = Invoke-QuestAdb $adb ($target + @('shell','getprop','ro.product.cpu.abilist'))
        if ('arm64-v8a' -notin ($abis -split ',')) { throw 'Устройство не объявляет поддержку arm64-v8a.' }
        $query = $target + @('shell','pm','list','packages','--show-versioncode',$package)
        function Read-NfInstalledCode {
            $list = Invoke-QuestAdb $adb $query
            $found = @($list -split '\r?\n' | Where-Object { $_ -cmatch '^package:org\.openstreamxr\.desktop(\s|$)' })
            if (!$found.Count -and !$list) { return 0L }
            if ($found.Count -ne 1 -or $found[0] -cnotmatch '^package:org\.openstreamxr\.desktop\s+versionCode:(\d+)\s*$') {
                throw 'Не удалось однозначно определить установленную версию APK.'
            }
            return [long]$Matches[1]
        }
        $installed = Read-NfInstalledCode
        if ($installed -gt $code) { throw "Понижение версии запрещено. На Quest код $installed, в файле код $code." }
        if (!$PSCmdlet.ShouldProcess("$model, NERVEFRAME $version ($code)", 'Установка с сохранением данных')) { return }
        $status = Invoke-QuestAdb $adb ($target + @('install','-r',$apk.FullName))
        if ($status -notmatch '(?m)^Success\s*$') { throw 'Нет подтверждения установки от ADB.' }
        if ((Read-NfInstalledCode) -ne $code) { throw 'После установки код версии на Quest не совпал с ожидаемым.' }
        Write-Output "Установлена NERVEFRAME $version на $model. Откройте приложение в шлеме вручную."
    } finally { $stream.Dispose() }
}

if ($MyInvocation.InvocationName -ne '.') {
    $ErrorActionPreference = 'Stop'
    if ($ListDevices) {
        Get-QuestDevices (Resolve-QuestAdb $AdbPath)
    } else {
        Invoke-NerveframeInstall @PSBoundParameters
    }
}
