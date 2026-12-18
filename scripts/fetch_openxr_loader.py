"""Fetch the pinned Khronos Android loader and record its provenance."""

import hashlib
import json
import argparse
from pathlib import Path
import urllib.request
import urllib.error
import time
import zipfile


VERSION = "1.1.65"
PROJECT = Path(__file__).resolve().parents[1]
WORKSPACE = PROJECT.parents[1]
DEST = WORKSPACE / "work" / "deps" / "openxr-loader"
BASE = (
    "https://repo.maven.apache.org/maven2/org/khronos/openxr/"
    f"openxr_loader_for_android/{VERSION}/openxr_loader_for_android-{VERSION}"
)


def fetch(url: str) -> bytes:
    request = urllib.request.Request(url, headers={"User-Agent": "OpenStreamXR-build/0.1"})
    for attempt in range(3):
        try:
            with urllib.request.urlopen(request, timeout=45) as response:
                return response.read()
        except (urllib.error.URLError, TimeoutError):
            if attempt == 2:
                raise
            time.sleep(attempt + 1)
    raise AssertionError("unreachable")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument('--destination', type=Path, default=DEST)
    dest = parser.parse_args().destination
    dest.mkdir(parents=True, exist_ok=True)
    aar = dest / f"openxr_loader_for_android-{VERSION}.aar"
    if not aar.exists():
        aar.write_bytes(fetch(BASE + ".aar"))
    data = aar.read_bytes()
    expected_sha1 = fetch(BASE + ".aar.sha1").decode().split()[0].lower()
    actual_sha1 = hashlib.sha1(data).hexdigest()
    if actual_sha1 != expected_sha1:
        raise SystemExit("Khronos loader checksum does not match Maven Central")
    with zipfile.ZipFile(aar) as archive:
        library = archive.read("jni/arm64-v8a/libopenxr_loader.so")
    (dest / "libopenxr_loader.so").write_bytes(library)
    provenance = {
        "version": VERSION,
        "url": BASE + ".aar",
        "verifiedPublishedSha1": actual_sha1,
        "sha256": hashlib.sha256(data).hexdigest(),
        "arm64LibrarySha256": hashlib.sha256(library).hexdigest(),
    }
    (dest / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
    (dest / "artifact.pom").write_bytes(fetch(BASE + ".pom"))
    print(json.dumps(provenance, indent=2))


if __name__ == "__main__":
    main()
