#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Prepare the pinned ALVR source/submodule in the configured external work cache."""
import json
import os
from pathlib import Path
import subprocess

REVISION = 'a9f6542fa507a841f40ab4f3fcb531427cd02550'
OPENVR_REVISION = '4c85abcb7f7f1f02adaf3812018c99fc593bc341'
UPSTREAM = 'https://github.com/alvr-org/ALVR.git'


def git(directory: Path | None, *arguments: str, capture: bool = False) -> str:
    command = ['git']
    # Retain TLS verification; use Git for Windows' alternative verified TLS
    # backend to avoid the Schannel handshake failure observed on this host.
    if os.name == 'nt':
        command += ['-c', 'http.sslBackend=openssl']
    if directory is not None:
        command += ['-C', str(directory)]
    result = subprocess.run(command + list(arguments), check=True, text=True,
                            stdout=subprocess.PIPE if capture else None)
    return result.stdout.strip() if capture else ''


def main() -> None:
    project = Path(__file__).resolve().parents[1]
    config = json.loads((project / '.local/toolchain.json').read_text(encoding='utf-8-sig'))
    source = Path(config['workRoot']) / 'deps/alvr-source/20.14.1'
    if not source.exists():
        source.parent.mkdir(parents=True, exist_ok=True)
        git(None, '-c', 'advice.detachedHead=false', 'clone', '--depth', '1',
            '--branch', 'v20.14.1', UPSTREAM, str(source))
    if git(source, 'rev-parse', 'HEAD', capture=True) != REVISION:
        raise RuntimeError('Existing source is at another revision; no checkout/reset was performed')
    if git(source, 'status', '--porcelain', '--untracked-files=no', capture=True):
        raise RuntimeError('Existing source has tracked changes; preserve them and use a separate build cache')
    git(source, 'submodule', 'update', '--init', '--depth', '1', 'openvr')
    if git(source / 'openvr', 'rev-parse', 'HEAD', capture=True) != OPENVR_REVISION:
        raise RuntimeError('Unexpected OpenVR submodule revision')
    if git(source / 'openvr', 'status', '--porcelain', '--untracked-files=no', capture=True):
        raise RuntimeError('OpenVR source has local changes')
    provenance = {'sourceRoot': str(source), 'revision': REVISION,
                  'openvrRevision': OPENVR_REVISION, 'upstream': UPSTREAM, 'version': '20.14.1'}
    (project / '.local/alvr-source.json').write_text(json.dumps(provenance, indent=2) + '\n', encoding='utf-8')
    print('Pinned ALVR and OpenVR source ready; no installer, application or driver was started.')


if __name__ == '__main__':
    main()
