#!/usr/bin/env python3
"""Install the checksum-pinned V8 158 SDK for a release build."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import tarfile
import urllib.request

VERSION = '158.0.0'
BASE = 'https://github.com/miaskiewicz/turbo-dom/releases/download/turbo-dom-v8-158.0.0/'
PINS = {
    'aarch64-apple-darwin': '1dbcb87ae5ffd8ec3c06846136bd787dc1f23b1e3718a6111f4a1310595db931',
    'aarch64-unknown-linux-gnu': '448a71389df328043829fb14969481342683dbdf72847543eca4f5fb5f9e602f',
    'x86_64-pc-windows-msvc': '5362e88c65a2a42860c8df4effe97b979909481fcd4f435d4cb9b0dea7883d03',
    'x86_64-unknown-linux-gnu': '8c2ffb2419b6d087cdbd2c365acaf40d615e19bfc775b9b4296dc0e62f74b6b6',
}


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def install(bundle, target, destination, expected):
    if digest(bundle) != expected:
        raise ValueError('V8 SDK bundle checksum mismatch')
    destination.mkdir(parents=True, exist_ok=True)
    with tarfile.open(bundle, 'r:gz') as archive:
        members = archive.getmembers()
        for item in members:
            path = Path(item.name)
            if path.is_absolute() or '..' in path.parts or not (item.isfile() or item.isdir()):
                raise ValueError('V8 SDK contains unsafe archive entry')
        archive.extractall(destination, members=members, filter='data')
    manifests = list(destination.rglob('sdk.json'))
    if len(manifests) != 1:
        raise ValueError('V8 SDK must contain one manifest')
    manifest_path = manifests[0]
    data = json.loads(manifest_path.read_text())
    if (data.get('schema') != 1 or data.get('target') != target or data.get('variant') != 'simdutf'
            or data.get('identity', {}).get('package') != 'turbo-dom-v8'
            or data.get('identity', {}).get('version') != VERSION):
        raise ValueError('V8 SDK identity mismatch')
    result = {}
    for key, name, pin in [('RUSTY_V8_ARCHIVE', 'archive', 'archiveSha256'),
                           ('RUSTY_V8_SRC_BINDING_PATH', 'binding', 'bindingSha256')]:
        part = Path(data[name])
        if part.is_absolute() or len(part.parts) != 1 or part.name in ('.', '..'):
            raise ValueError('V8 SDK manifest path is unsafe')
        file = manifest_path.parent / part
        if not file.is_file() or file.is_symlink() or digest(file) != data[pin]:
            raise ValueError('V8 SDK component checksum mismatch')
        result[key] = str(file.resolve())
        result[key.replace('_PATH', '') + '_SHA256'] = data[pin]
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--target', required=True, choices=sorted(PINS))
    parser.add_argument('--directory', required=True, type=Path)
    args = parser.parse_args()
    root = args.directory.resolve()
    root.mkdir(parents=True, exist_ok=True)
    filename = f'turbo-dom-v8-{VERSION}-{args.target}-simdutf.tar.gz'
    bundle = root / filename
    urllib.request.urlretrieve(BASE + filename, bundle)
    result = install(bundle, args.target, root / 'sdk', PINS[args.target])
    env_file = os.environ.get('GITHUB_ENV')
    if not env_file:
        raise ValueError('GITHUB_ENV must name the workflow environment file')
    if any('\n' in value or '\r' in value for value in result.values()):
        raise ValueError('V8 SDK path contains a newline')
    with open(env_file, 'a', encoding='utf-8') as output:
        for name, value in result.items():
            output.write(f'{name}={value}\n')


if __name__ == '__main__':
    main()
