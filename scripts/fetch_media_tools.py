"""Fetch the pinned LGPL shared FFmpeg tools into the local work cache."""
# SPDX-License-Identifier: MIT OR Apache-2.0
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import time
import urllib.error
import urllib.request
import zipfile

RELEASE = "autobuild-2026-11-06-12-50"
ASSET = "ffmpeg-n9.0.2-47-gb204e94e90-win64-lgpl-shared-9.0.zip"
SHA256 = "8e83cbb02c058677319058cdbd05dfb1871bf263af4f9e8fb104199378fe78ee"
URL = f"https://github.com/BtbN/FFmpeg-Builds/releases/download/{RELEASE}/{ASSET}"
FFMPEG_COMMIT = "b204e94e90fca64045e9ca7dd44c65678c7eb29e"
BUILD_COMMIT = "c63bb308a1de656b425c132a8102f8fd5389afc5"


def digest(path: Path) -> str:
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def fetch_bytes(url: str) -> bytes:
    request = urllib.request.Request(url, headers={"User-Agent": "OpenStreamXR/0.3"})
    for attempt in range(3):
        try:
            with urllib.request.urlopen(request, timeout=30) as response:
                return response.read()
        except (urllib.error.URLError, TimeoutError):
            if attempt == 2:
                raise
            time.sleep(attempt + 1)
    raise AssertionError("unreachable")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--toolchain-config", type=Path)
    args = parser.parse_args()
    project = Path(__file__).resolve().parents[1]
    config_path = args.toolchain_config or project / ".local/toolchain.json"
    config = json.loads(config_path.read_text(encoding="utf-8-sig"))
    cache = Path(config["workRoot"]) / "deps/ffmpeg"
    cache.mkdir(parents=True, exist_ok=True)
    archive = cache / ASSET
    if not archive.exists() or digest(archive) != SHA256:
        partial = archive.with_suffix(".zip.part")
        for attempt in range(3):
            try:
                request = urllib.request.Request(URL, headers={"User-Agent": "OpenStreamXR/0.3"})
                with urllib.request.urlopen(request, timeout=45) as response, partial.open("wb") as output:
                    shutil.copyfileobj(response, output, length=1024 * 1024)
                break
            except (urllib.error.URLError, TimeoutError):
                if attempt == 2:
                    raise
                time.sleep(attempt + 1)
        if digest(partial) != SHA256:
            raise SystemExit("FFmpeg archive SHA-256 does not match pinned upstream digest")
        partial.replace(archive)
    destination = cache / ASSET.removesuffix(".zip")
    if not destination.exists():
        with zipfile.ZipFile(archive) as source:
            for item in source.infolist():
                resolved = (cache / item.filename).resolve()
                if not resolved.is_relative_to(cache.resolve()):
                    raise SystemExit("Unsafe path in FFmpeg archive")
            source.extractall(cache)
    binaries = list(destination.rglob("ffmpeg.exe"))
    if len(binaries) != 1:
        raise SystemExit(f"Expected one ffmpeg.exe, got {len(binaries)}")
    binary = binaries[0]
    notices = project / "third_party/ffmpeg"
    notices.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(destination / "LICENSE.txt", notices / "LICENSE.LGPLv3.txt")
    source_notices = {
        "COPYING.GPLv3": f"https://raw.githubusercontent.com/FFmpeg/FFmpeg/{FFMPEG_COMMIT}/COPYING.GPLv3",
        "BtbN-build-recipes-LICENSE": f"https://raw.githubusercontent.com/BtbN/FFmpeg-Builds/{BUILD_COMMIT}/LICENSE",
    }
    for name, url in source_notices.items():
        target = notices / name
        if not target.exists():
            target.write_bytes(fetch_bytes(url))
    reports = {
        "version.txt": ["-version"],
        "license.txt": ["-L"],
        "buildconf.txt": ["-buildconf"],
        "ddagrab-options.txt": ["-hide_banner", "-h", "filter=ddagrab"],
        "h264_nvenc-options.txt": ["-hide_banner", "-h", "encoder=h264_nvenc"],
        "av1_nvenc-options.txt": ["-hide_banner", "-h", "encoder=av1_nvenc"],
        "hevc_nvenc-options.txt": ["-hide_banner", "-h", "encoder=hevc_nvenc"],
        "matroska-options.txt": ["-hide_banner", "-h", "muxer=matroska"],
    }
    outputs = {}
    for name, command in reports.items():
        result = subprocess.run([str(binary), *command], capture_output=True, text=True, timeout=30, check=True)
        value = result.stdout + result.stderr
        (notices / name).write_text(value, encoding="utf-8")
        outputs[name] = value
    buildconf = outputs["buildconf.txt"]
    if "--enable-gpl" in buildconf or "--enable-nonfree" in buildconf:
        raise SystemExit("Pinned build unexpectedly enables GPL or nonfree features")
    if "ddagrab" not in outputs["ddagrab-options.txt"] or "h264_nvenc" not in outputs["h264_nvenc-options.txt"]:
        raise SystemExit("Expected GPU capture/encode features are unavailable")
    if "av1_nvenc" not in outputs["av1_nvenc-options.txt"] or "hevc_nvenc" not in outputs["hevc_nvenc-options.txt"]:
        raise SystemExit("Expected AV1/HEVC hardware encoder interfaces are unavailable")
    provenance = {
        "supplier": "BtbN/FFmpeg-Builds",
        "release": RELEASE,
        "asset": ASSET,
        "downloadUrl": URL,
        "archiveSha256": SHA256,
        "sha256Source": f"https://github.com/BtbN/FFmpeg-Builds/releases/tag/{RELEASE} (GitHub asset digest)",
        "executableSha256": digest(binary),
        "sourceRepository": "https://github.com/FFmpeg/FFmpeg",
        "ffmpegRevision": FFMPEG_COMMIT,
        "buildRecipes": f"https://github.com/BtbN/FFmpeg-Builds/tree/{BUILD_COMMIT}",
        "reportedLicense": "LGPL-3.0-or-later",
        "upstreamRetention": "Dated daily releases are retained for 14 days; preserve the verified local cache. A future replacement needs a separately reviewed pin.",
        "sharedBinaryHashes": {p.name: digest(p) for p in sorted(binary.parent.glob("*.dll"))},
        "distribution": "External LGPL shared process. The OpenStreamXR Rust executable does not link libav*. DLLs must stay beside ffmpeg.exe.",
    }
    (notices / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n", encoding="utf-8")
    local = {"ffmpegExe": str(binary), "ffmpegRoot": str(destination), "release": RELEASE, "sha256": SHA256}
    (project / ".local/media-tools.json").write_text(json.dumps(local, indent=2) + "\n", encoding="utf-8")
    (cache / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"ffmpegExe": str(binary), "release": RELEASE, "archiveVerified": True}))


if __name__ == "__main__":
    main()
