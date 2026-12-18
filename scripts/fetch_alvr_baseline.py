#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Fetch an unchanged, pinned upstream ALVR baseline. Does not install or run it."""
from __future__ import annotations

import hashlib
import json
from pathlib import Path, PurePosixPath
import time
import urllib.request
import zipfile

VERSION = '20.14.1'
COMMIT = 'a9f6542fa507a841f40ab4f3fcb531427cd02550'
RELEASE = 'https://github.com/alvr-org/ALVR/releases/tag/v20.14.1'
BASE = 'https://github.com/alvr-org/ALVR/releases/download/v20.14.1/'
ASSETS = {
    'alvr_client_android.apk': (20936003, 'be68feeb02665e3d69f1cdbcabf38ea4d15c42868a7ec6b5e698dbefee4e4e36'),
    'alvr_streamer_windows.zip': (82981131, '6fbb85432822e9e3162d29b2919cd843bd9805262aef0c4797ffec7c57654a83'),
}


def digest(path: Path) -> str:
    with path.open('rb') as source:
        return hashlib.file_digest(source, 'sha256').hexdigest()


def download(root: Path, name: str, size: int, expected: str) -> Path:
    target = root / name
    if target.is_file() and target.stat().st_size == size and digest(target) == expected:
        print(f'Cached and verified: {name}', flush=True)
        return target
    temporary = root / (name + '.partial')
    for attempt in range(3):
        try:
            request = urllib.request.Request(BASE + name, headers={'User-Agent': 'OpenStreamXR-Baseline/0.1'})
            with urllib.request.urlopen(request, timeout=30) as response, temporary.open('wb') as output:
                total = 0
                while chunk := response.read(1024 * 1024):
                    total += len(chunk)
                    if total > size:
                        raise ValueError(f'Unexpected asset size: {name}')
                    output.write(chunk)
            if temporary.stat().st_size != size or digest(temporary) != expected:
                raise ValueError(f'Pinned size/SHA-256 mismatch: {name}')
            temporary.replace(target)
            print(f'Downloaded and verified: {name}', flush=True)
            return target
        except Exception:
            if attempt == 2:
                raise
            time.sleep(2)
    raise AssertionError('unreachable')


def main() -> None:
    project = Path(__file__).resolve().parents[1]
    config = json.loads((project / '.local/toolchain.json').read_text(encoding='utf-8-sig'))
    root = Path(config['workRoot']) / 'deps/alvr-baseline' / VERSION
    root.mkdir(parents=True, exist_ok=True)
    assets = {name: download(root, name, *pin) for name, pin in ASSETS.items()}
    streamer = root / 'streamer'
    marker = streamer / '.openstreamxr-extracted.json'
    if not marker.exists():
        with zipfile.ZipFile(assets['alvr_streamer_windows.zip']) as archive:
            for item in archive.infolist():
                path = PurePosixPath(item.filename.replace('\\', '/'))
                if path.is_absolute() or '..' in path.parts or any(':' in part for part in path.parts):
                    raise ValueError('Unsafe archive path')
                if ((item.external_attr >> 16) & 0o170000) == 0o120000:
                    raise ValueError('Symlinks are not expected in the Windows baseline')
            archive.extractall(streamer)
        marker.write_text(json.dumps({'archiveSha256': ASSETS['alvr_streamer_windows.zip'][1]}) + '\n', encoding='utf-8')
    provenance = {
        'version': VERSION, 'commit': COMMIT, 'release': RELEASE,
        'hashSource': 'GitHub release asset SHA-256 digests checked on 2026-11-06',
        'apk': str(assets['alvr_client_android.apk']), 'streamerRoot': str(streamer),
        'assets': {name: {'url': BASE + name, 'bytes': pin[0], 'sha256': pin[1]} for name, pin in ASSETS.items()},
        'scope': 'Unchanged upstream PCVR baseline, not OpenStreamXR implementation or redistributed source',
        'licenseNote': 'Windows upstream release is GPL-enabled; root MIT is not a complete binary license inventory. See docs/ALVR_BASELINE.md.',
    }
    (root / 'provenance.json').write_text(json.dumps(provenance, indent=2) + '\n', encoding='utf-8')
    (project / '.local/alvr-baseline.json').write_text(json.dumps(provenance, indent=2) + '\n', encoding='utf-8')
    print(json.dumps({'version': VERSION, 'streamerRoot': str(streamer), 'installed': False, 'executed': False}))


if __name__ == '__main__':
    main()
