# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
[CmdletBinding()]
param(
    [switch]$DownloadMedia,
    [string]$TestedHostDirectory
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$tc = Get-Content -LiteralPath (Join-Path $root '.local/toolchain.json') -Raw | ConvertFrom-Json
$stamp = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfffZ')
$version = ([xml](Get-Content -LiteralPath (Join-Path $root 'AndroidManifest.xml') -Raw)).manifest.versionName
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Unexpected app version.' }
$name = if ($DownloadMedia) { "NERVEFRAME-Host-$version-win-x64" } else { "NERVEFRAME-Host-$version-local-x64" }
$out = Join-Path $root "artifacts/host-kit-$stamp"
$kit = Join-Path $out $name
$audit = Join-Path $out 'audit'
$null = [IO.Directory]::CreateDirectory($audit)
$dev = if ($TestedHostDirectory) { (Get-Item -LiteralPath $TestedHostDirectory).FullName } else { Join-Path $root 'artifacts/windows-host' }
$checked = Get-Content -LiteralPath (Join-Path $dev 'build-info.json') -Raw | ConvertFrom-Json
$target = 'x86_64-pc-windows-gnu'
function Assert-KitHash([string]$Path, [string]$Sha256) {
    if ($Sha256 -notmatch '^[a-f0-9]{64}$' -or
        (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne $Sha256) {
        throw ('SHA-256 mismatch — ' + [IO.Path]::GetFileName($Path))
    }
}
$verifiedBinary = Join-Path $dev 'openstreamxr-host.exe'
Assert-KitHash $verifiedBinary $checked.sha256
if ($checked.target -ne $target -or $checked.tests -ne 'passed') {
    throw 'Build and test the regular Windows host before preparing a local kit.'
}
$inputs = @(
    Get-Item -LiteralPath (Join-Path $root 'Cargo.lock'),(Join-Path $root 'Cargo.toml')
    foreach ($crate in 'windows-host','stream-protocol','desktop-control') {
        Get-Item -LiteralPath (Join-Path $root "crates/$crate/Cargo.toml")
        Get-ChildItem -LiteralPath (Join-Path $root "crates/$crate/src") -Recurse -File
    }
)
if ($inputs | Where-Object LastWriteTimeUtc -GT ([DateTime]$checked.builtAtUtc).ToUniversalTime()) {
    throw 'The Windows source is newer than the tested build. Run Build-Host.ps1 before packaging.'
}
# Rust panic strings can contain local paths. Remap in a private target directory
# without touching the currently installed binary or starting a LAN test session.
$build = Join-Path $out 'remapped'
$isolatedConfig = Join-Path $root ".local/local-kit-$stamp.json"
$metadata = Join-Path $root ".local/windows-notices-$stamp.json"
$envNames = 'CARGO_HOME','RUSTUP_HOME','CARGO_TARGET_DIR','CARGO_ENCODED_RUSTFLAGS',
    'CARGO_NET_OFFLINE','CARGO_BUILD_JOBS','CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER','PATH'
$saved = @{}
foreach ($key in $envNames) { $saved[$key] = [Environment]::GetEnvironmentVariable($key) }
Push-Location $root
try {
    $tc | Select-Object -Property * -ExcludeProperty workRoot |
        Add-Member -NotePropertyName workRoot -NotePropertyValue (Join-Path $tc.workRoot 'host-kit') -PassThru |
        ConvertTo-Json -Depth 20 | Set-Content -LiteralPath $isolatedConfig -Encoding utf8NoBOM
    $env:CARGO_BUILD_JOBS = '2'
    $env:CARGO_NET_OFFLINE = 'true'
    $env:CARGO_ENCODED_RUSTFLAGS = @(
        "--remap-path-prefix=$env:USERPROFILE=home"
        "--remap-path-prefix=$root=nerveframe"
        "--remap-path-prefix=$($tc.workRoot)=build"
        "--remap-path-prefix=$($tc.cargoHome)=cargo"
        '-Cstrip=symbols'
    ) -join [char]31
    & (Join-Path $PSScriptRoot 'Build-Host.ps1') -ToolchainConfig $isolatedConfig -ArtifactDirectory $build -SkipTests
    & $tc.cargoExe metadata --offline --locked --format-version 1 --filter-platform $target |
        Set-Content -LiteralPath $metadata -Encoding utf8NoBOM
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed.' }
    $loader = Join-Path $tc.workRoot 'deps/openxr-loader/openxr_loader_for_android-1.1.65.aar'
    & $tc.pythonExe (Join-Path $PSScriptRoot 'collect_licenses.py') --metadata $metadata --loader-aar $loader --project-root $audit
    if ($LASTEXITCODE -ne 0) { throw 'Review the missing dependency notices.' }
} finally {
    Pop-Location
    foreach ($key in $envNames) { [Environment]::SetEnvironmentVariable($key,$saved[$key]) }
    [IO.File]::Delete($isolatedConfig)
    [IO.File]::Delete($metadata)
}
$info = Get-Content -LiteralPath (Join-Path $build 'build-info.json') -Raw | ConvertFrom-Json
$hostBinary = Join-Path $build 'openstreamxr-host.exe'
Assert-KitHash $hostBinary $info.sha256
$bytes = [IO.File]::ReadAllBytes($hostBinary)
if ([Text.Encoding]::ASCII.GetString($bytes) -match '(?i)[a-z]:\\[a-z]' -or
    [Text.Encoding]::Unicode.GetString($bytes) -match '(?i)[a-z]:\\[a-z]') {
    throw 'Absolute Windows path detected in the remapped executable.'
}
# Copy only paths named in the kit list or verified source inventories.
$null = [IO.Directory]::CreateDirectory($kit)
function Copy-KitItem([string]$Source, [string]$Relative, [string]$Sha256) {
    if ($Relative -notmatch '^[A-Za-z0-9_./+ -]+$' -or $Relative -match '(^|/)\.' -or $Relative.StartsWith('/')) {
        throw 'Invalid relative kit path.'
    }
    $item = Get-Item -LiteralPath $Source
    if ($item.PSIsContainer -or $item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Expected an ordinary file.' }
    $dest = Join-Path $kit $Relative
    $null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest))
    [IO.File]::Copy($item.FullName, $dest, $false)
    if ($Sha256) { Assert-KitHash $dest $Sha256 }
}
foreach ($relative in @(
    'NERVEFRAME Host.cmd', 'LICENSE-MIT', 'LICENSE-APACHE',
    'scripts/Open-NerveframeHost.ps1', 'scripts/NerveframeHost.xaml',
    'scripts/Start-DesktopSession.ps1', 'scripts/Stop-DesktopSession.ps1', 'scripts/Manage-LanPairing.ps1',
    'scripts/Open-PcvrSettings.ps1', 'scripts/Manage-PcvrClients.ps1', 'scripts/Open-GameLibrary.ps1'
)) { Copy-KitItem (Join-Path $root $relative) $relative }
Copy-KitItem (Join-Path $root 'docs/HOST_KIT.md') 'README.md'
Copy-KitItem $hostBinary 'artifacts/windows-host/openstreamxr-host.exe' $info.sha256
Copy-KitItem (Join-Path $build 'build-info.json') 'artifacts/windows-host/build-info.json'
if ($DownloadMedia) {
    Copy-KitItem (Join-Path $root 'Install Media.cmd') 'Install Media.cmd'
    Copy-KitItem (Join-Path $root 'scripts/Install-HostMedia.ps1') 'scripts/Install-HostMedia.ps1'
    Copy-KitItem (Join-Path $root 'third_party/ffmpeg/windows-lgpl-download.json') 'third_party/ffmpeg/provenance.json'
} else {
    foreach ($relative in @(
        'docs/MEDIA_TOOLCHAIN.md', 'third_party/ffmpeg/provenance.json',
        'third_party/ffmpeg/BtbN-build-recipes-LICENSE', 'third_party/ffmpeg/COPYING.GPLv3',
        'third_party/ffmpeg/LICENSE.LGPLv3.txt', 'third_party/ffmpeg/buildconf.txt',
        'third_party/ffmpeg/version.txt', 'third_party/ffmpeg/license.txt'
    )) { Copy-KitItem (Join-Path $root $relative) $relative }
}
$pin = Get-Content -LiteralPath (Join-Path $kit 'third_party/ffmpeg/provenance.json') -Raw | ConvertFrom-Json -AsHashtable
if ($pin.sharedBinaryHashes.Count -ne 7 -or $pin.reportedLicense -ne 'LGPL-3.0-or-later') { throw 'Review changed FFmpeg pin.' }
if (-not $DownloadMedia) {
    $media = Get-Content -LiteralPath (Join-Path $root '.local/media-tools.json') -Raw | ConvertFrom-Json
    $mediaFolder = [IO.Path]::GetDirectoryName($media.ffmpegExe)
    Copy-KitItem $media.ffmpegExe 'media/bin/ffmpeg.exe' $pin.executableSha256
    foreach ($dll in $pin.sharedBinaryHashes.GetEnumerator()) {
        if ($dll.Key -cnotmatch '^[a-z0-9]+-[0-9]+\.dll$') { throw 'Unexpected FFmpeg library name.' }
        Copy-KitItem (Join-Path $mediaFolder $dll.Key) "media/bin/$($dll.Key)" $dll.Value
    }
}
# The shared collector includes the Android loader. This is a Windows-only kit,
# so keep exactly the Cargo entries and the LGPL shared-process notices.
$inventory = Get-Content -LiteralPath (Join-Path $audit 'third_party/dependencies.json') -Raw | ConvertFrom-Json -AsHashtable
$inventory.dependencies = @($inventory.dependencies | Where-Object name -NE 'openxr_loader_for_android')
$inventory.scope = "Windows $target Cargo metadata, including build tools and proc macros."
if ($inventory.inventory_contains_local_paths -or $inventory.missing_license_texts.Count -or
    $inventory.cargo_package_count -ne $inventory.dependencies.Count) { throw 'Incomplete Windows notice inventory.' }
$summary = [Collections.Generic.List[string]]::new()
$summary.Add('# NERVEFRAME Host notices')
$summary.Add('')
$summary.Add($inventory.scope)
$summary.Add('')
$summary.Add('This software is based in part on the work of the Independent JPEG Group. The jpeg-encoder IJG terms and copyright notices are preserved in its source-header notice.')
$summary.Add('')
if ($DownloadMedia) {
    $summary.Add('FFmpeg is a separate download from the [upstream Windows builds](https://github.com/FFmpeg-Builds/FFmpeg-Builds). Only the [checksums and origin](third_party/ffmpeg/provenance.json) are packaged. The downloaded build reports LGPL-3.0-or-later. See [FFmpeg licensing](https://ffmpeg.org/legal.html).')
} else {
    $summary.Add('The separate FFmpeg executable and shared libraries are included for local testing. See [FFmpeg licenses and hashes](third_party/ffmpeg) and [distribution limits](docs/MEDIA_TOOLCHAIN.md).')
}
$summary.Add('')
$summary.Add('| Cargo package | Version | Declared license |')
$summary.Add('| --- | --- | --- |')
foreach ($dep in $inventory.dependencies) {
    if (-not $dep.notices.Count) { throw ('Missing notices for ' + $dep.name) }
    foreach ($notice in $dep.notices) {
        if (-not $notice.path.StartsWith('third_party/cargo/') -or -not $notice.sha256) { throw 'Invalid Cargo notice path or digest.' }
        Copy-KitItem (Join-Path $audit $notice.path) $notice.path $notice.sha256
    }
    $folder = $dep.notices[0].path.Split('/')[2]
    $summary.Add("| [$($dep.name)](third_party/cargo/$folder) | $($dep.version) | $($dep.license) |")
}
$summary | Set-Content -LiteralPath (Join-Path $kit 'THIRD_PARTY.md') -Encoding utf8NoBOM
$inventory | ConvertTo-Json -Depth 20 | Set-Content -LiteralPath (Join-Path $kit 'third_party/dependencies.json') -Encoding utf8NoBOM
$contents = [ordered]@{}
foreach ($file in (Get-ChildItem -LiteralPath $kit -Recurse -File -Force | Sort-Object FullName)) {
    $relative = [IO.Path]::GetRelativePath($kit,$file.FullName).Replace('\','/')
    if ($relative -match '(^|/)\.local(/|$)|\.(key|jks|pfx|keystore|log|apk|sys)$|(^|/)driver_') {
        throw ('Unexpected kit content — ' + $relative)
    }
    if ($DownloadMedia -and $relative -ne 'artifacts/windows-host/openstreamxr-host.exe' -and
        $relative -match '(^|/)media/|\.(exe|dll|zip|msi|7z)$') {
        throw ('Unexpected bundled binary — ' + $relative)
    }
    if ($file.Extension -notin '.exe','.dll') {
        $body = [IO.File]::ReadAllText($file.FullName)
        if ($body -match '(?i)\b[a-z]:[\\/][a-z]' -or $body.Contains($env:USERPROFILE)) {
            throw ('Absolute Windows path in ' + $relative)
        }
    }
    $contents[$relative] = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
}
$manifest = [ordered]@{
    kind=$(if ($DownloadMedia) { 'windows-host-media-download' } else { 'local-test-only' })
    mediaBundled=(-not $DownloadMedia)
    version=$version; target=$target
    testedDevelopmentHost=$checked.sha256; remappedHost=$info.sha256
    checks='Development host passed tests. Rebuilt offline with path remapping and symbols stripped. No runtime tests on this portable binary.'
    cargoNotices=$inventory.dependencies.Count
    ffmpegVersion=$pin.release
    files=$contents
}
$manifest | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $kit 'manifest.json') -Encoding utf8NoBOM
$archive = Join-Path $out "$name.zip"
[IO.Compression.ZipFile]::CreateFromDirectory($kit,$archive,[IO.Compression.CompressionLevel]::Fastest,$true)
$zip = [IO.Compression.ZipFile]::OpenRead($archive)
try {
    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    $contents['manifest.json'] = (Get-FileHash -LiteralPath (Join-Path $kit 'manifest.json') -Algorithm SHA256).Hash
    foreach ($entry in $zip.Entries) {
        if (-not $entry.FullName.StartsWith("$name/")) { throw 'Unexpected archive path.' }
        $relative = $entry.FullName.Substring($name.Length+1)
        if (-not $seen.Add($relative) -or -not $contents.Contains($relative)) { throw 'Duplicate or unknown archive entry.' }
        $source = $entry.Open()
        try {
            if ([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($source)) -ne $contents[$relative]) {
                throw ('Archive verification failed — ' + $relative)
            }
        } finally { $source.Dispose() }
    }
    if ($seen.Count -ne $contents.Count) { throw 'Archive file count mismatch.' }
} finally { $zip.Dispose() }
$digest = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
"$digest  $name.zip" | Set-Content -LiteralPath "$archive.sha256" -Encoding ascii
[pscustomobject]@{ archive=$archive; sha256=$digest; remappedHost=$info.sha256; files=$contents.Count; windowsDependencies=$inventory.dependencies.Count }
