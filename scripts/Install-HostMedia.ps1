# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.2
[CmdletBinding(DefaultParameterSetName='Interactive')]
param(
    [Parameter(Mandatory, ParameterSetName='Download')][switch]$Download,
    [Parameter(Mandatory, ParameterSetName='Offline')][string]$ArchivePath
)

$ErrorActionPreference = 'Stop'
if (-not $IsWindows -or [Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64') {
    throw 'NERVEFRAME Host требует Windows x64.'
}
$root = Split-Path -Parent $PSScriptRoot
$media = Join-Path $root 'media'
$pinFile = Join-Path $root 'third_party/ffmpeg/windows-lgpl-download.json'
if (-not [IO.File]::Exists($pinFile)) { $pinFile = Join-Path $root 'third_party/ffmpeg/provenance.json' }
if (Test-Path -LiteralPath (Join-Path $root '.local/media-tools.json')) {
    throw 'Здесь уже настроен локальный FFmpeg. Распакуйте Host в отдельную папку, чтобы сохранить текущее подключение.'
}
# Bind the pin to this installer even when called from a different directory.
$pin = Get-Content -LiteralPath $pinFile -Raw | ConvertFrom-Json -AsHashtable
$source = 'https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-shared-9.1.zip'
$digest = '6a8af335105d39a89a4314b03d913e5e2d37a54301ba3c88e9d4a02b04fdced7'
$size = 82792900
if ($pin.downloadUrl -cne $source -or $pin.archiveSha256 -cne $digest -or $pin.archiveBytes -ne $size -or
    $pin.asset -cne ([uri]$source).Segments[-1] -or $pin.reportedLicense -ne 'LGPL-3.0-or-later' -or
    $pin.sharedBinaryHashes.Count -ne 7) { throw 'Версия или источник FFmpeg не совпадает с установщиком.' }
$expected = [ordered]@{'bin/ffmpeg.exe'=$pin.executableSha256; 'LICENSE.txt'=$pin.licenseSha256}
foreach ($dll in $pin.sharedBinaryHashes.GetEnumerator()) {
    if ($dll.Key -cnotmatch '^[a-z0-9]+-[0-9]+\.dll$') { throw 'Некорректное имя библиотеки.' }
    $expected["bin/$($dll.Key)"] = $dll.Value
}

function Assert-HostMedia([string]$Folder) {
    $bin = Join-Path $Folder 'bin'
    foreach ($directory in $Folder,$bin) {
        if (-not [IO.Directory]::Exists($directory) -or [IO.File]::GetAttributes($directory) -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Папка видеокомпонентов неполна. Распакуйте Host в новую папку.'
        }
    }
    foreach ($path in [IO.Directory]::EnumerateFiles($bin)) {
        if (-not $expected.Contains('bin/' + [IO.Path]::GetFileName($path))) { throw 'В папке FFmpeg обнаружен посторонний файл.' }
    }
    foreach ($entry in $expected.GetEnumerator()) {
        $path = Join-Path $Folder $entry.Key
        if ($entry.Value -cnotmatch '^[0-9a-f]{64}$' -or -not [IO.File]::Exists($path) -or
            [IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint -or
            (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $entry.Value) {
            throw ('Ошибка проверки SHA-256 файла ' + $entry.Key + '. Распакуйте Host в новую папку.')
        }
    }
}

function Save-HostMediaArchive([string]$Target) {
    $handler = [Net.Http.HttpClientHandler]::new()
    $handler.AllowAutoRedirect = $false
    $client = [Net.Http.HttpClient]::new($handler)
    $client.DefaultRequestHeaders.UserAgent.ParseAdd('NERVEFRAME-Host/1.0')
    $client.Timeout = [TimeSpan]::FromMinutes(4)
    $limit = [Threading.CancellationTokenSource]::new([timespan]::FromMinutes(5))
    $url = [uri]$source
    try {
        for ($hop = 0; $hop -lt 4; $hop++) {
            if ($url.Scheme -ne 'https' -or -not $url.IsDefaultPort -or $url.UserInfo -or
                $url.Host -notin 'github.com','release-assets.githubusercontent.com','objects.githubusercontent.com') {
                throw 'Ссылка не ведёт на сервер загрузки GitHub.'
            }
            $response = $client.GetAsync($url, [Net.Http.HttpCompletionOption]::ResponseHeadersRead, $limit.Token).GetAwaiter().GetResult()
            try {
                if ([int]$response.StatusCode -in 301,302,303,307,308 -and $response.Headers.Location) {
                    $url = [uri]::new($url, $response.Headers.Location)
                    continue
                }
                if ([int]$response.StatusCode -ne 200) { throw ('HTTP ' + [int]$response.StatusCode) }
                if ($response.Content.Headers.ContentLength -and $response.Content.Headers.ContentLength -ne $size) {
                    throw 'Неожиданный размер загрузки.'
                }
                $inputStream = $response.Content.ReadAsStream()
                $outputStream = [IO.File]::Open($Target, 'CreateNew','Write','None')
                try {
                    $buffer = [byte[]]::new(131072)
                    $next = 10000000
                    while ($true) {
                        $n = $inputStream.ReadAsync($buffer,0,$buffer.Length,$limit.Token).GetAwaiter().GetResult()
                        if (-not $n) { break }
                        if ($outputStream.Position + $n -gt $size) { throw 'Превышен размер файла.' }
                        $outputStream.Write($buffer,0,$n)
                        if ($outputStream.Position -ge $next) {
                            Write-Host ('Получено {0} МБ' -f [int]($next/1000000))
                            $next += 10000000
                        }
                    }
                } finally { $outputStream.Dispose(); $inputStream.Dispose() }
                return
            } finally { $response.Dispose() }
        }
        throw 'Слишком много перенаправлений.'
    } finally { $client.Dispose(); $limit.Dispose() }
}

if (Test-Path -LiteralPath $media) {
    Assert-HostMedia $media
    Write-Output 'Видеокомпоненты уже установлены. SHA-256 проверены. Откройте NERVEFRAME Host.cmd.'
    return
}
if ($PSCmdlet.ParameterSetName -eq 'Interactive') {
    Write-Host "NERVEFRAME Host  ·  FFmpeg 9.1 для Windows x64  ·  LGPL-3.0-or-later"
    Write-Host $source
    Write-Host 'Архив 83 МБ. Установка в папку media рядом с Host. Настройки Windows сохранятся.'
    if ((Read-Host 'Загрузить с GitHub? Введите Y или Д для подтверждения') -notin 'Y','Д') {
        Write-Output 'Загрузка отменена.'
        return
    }
}
$stage = Join-Path $root ('.media-setup-' + [guid]::NewGuid().ToString('N'))
$downloadFile = Join-Path $stage 'upstream.zip'
$staged = Join-Path $stage 'media'
$bin = Join-Path $staged 'bin'
$null = [IO.Directory]::CreateDirectory($bin)
try {
    if ($PSCmdlet.ParameterSetName -eq 'Offline') { $archive = (Get-Item -LiteralPath $ArchivePath).FullName }
    else {
        $archive = $downloadFile
        try { Save-HostMediaArchive $archive }
        catch { throw ('Загрузка с GitHub не завершена. Повторите попытку или передайте файл через -ArchivePath. ' + $_.Exception.Message) }
    }
    # Keep one read-only handle open through the digest check and extraction.
    $stream = [IO.File]::Open($archive,'Open','Read','Read')
    try {
        if ($stream.Length -ne $size -or [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream)) -ne $digest) {
            throw 'Размер или SHA-256 архива не совпадает с релизом. Установка отменена.'
        }
        $stream.Position = 0
        $zip = [IO.Compression.ZipArchive]::new($stream,[IO.Compression.ZipArchiveMode]::Read,$true)
        try {
            $prefix = [IO.Path]::GetFileNameWithoutExtension($pin.asset) + '/'
            foreach ($item in $expected.Keys) {
                $entry = $zip.GetEntry($prefix + $item)
                if (-not $entry -or $entry.Length -gt 128MB) { throw ('Неверное содержимое архива для ' + $item) }
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry,(Join-Path $staged $item),$false)
            }
        } finally { $zip.Dispose() }
    } finally { $stream.Dispose() }
    Assert-HostMedia $staged
    [IO.Directory]::Move($staged,$media)
    Write-Output 'FFmpeg и семь библиотек проверены и установлены. Откройте NERVEFRAME Host.cmd.'
} finally {
    # Never touch the supplied archive, another installation or unknown files.
    foreach ($item in $expected.Keys) {
        $path = Join-Path $staged $item
        if ([IO.File]::Exists($path)) { [IO.File]::Delete($path) }
    }
    if ([IO.File]::Exists($downloadFile)) { [IO.File]::Delete($downloadFile) }
    foreach ($folder in $bin,$staged,$stage) {
        if ([IO.Directory]::Exists($folder)) { [IO.Directory]::Delete($folder,$false) }
    }
}
