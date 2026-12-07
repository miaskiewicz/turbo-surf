#!/usr/bin/env python3
"""Prepare licensed transport distributions with explicit registry dependencies."""

import argparse
import copy
import fnmatch
import hashlib
import json
import posixpath
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent
PINS = {
    'http2': ('https://github.com/0x676e67/http2', '64d9982527dd975ee3c6d73e735e35ce72875866'),
    'wreq-proto': ('https://github.com/0x676e67/wreq-proto', '74aa79439c61b8f2d92395722614bdb440bbd729'),
    'wreq': ('https://github.com/0x676e67/wreq', 'bb52ee29b1a990fdf9b78a3861c2c92a5e90f6d7'),
    'wreq-util': ('https://github.com/0x676e67/wreq-util', '5715529002738f46eea86a7271f918f9374d3582'),
    'btls': ('https://github.com/0x676e67/btls', 'f5a8a483eca2e0b3f539f944604da3f8e14a910e'),
}
BORINGSSL = 'f1f2556a5dfa59e147d9d47279cc3f7f8a18b433'
PACKAGES = {'btls-sys': '0.5.6', 'btls': '0.5.6', 'tokio-btls': '0.5.6',
            'http2': '0.5.23', 'wreq-proto': '0.2.9', 'wreq-rt': '0.2.2-rc.8',
            'wreq': '0.16.8', 'wreq-util': '0.2.4'}
UPSTREAM_VERSIONS = {**PACKAGES, 'wreq': '0.16.5', 'wreq-util': '0.2.0', 'http2': '0.5.19', 'wreq-proto': '0.2.5', 'wreq-rt': '0.2.2-rc.4'}
PATCHES = {
    'wreq': ('wreq-0.16.5-surf.patch', 'cff678edf255660cf9b69e9a06759eb5d07345d1978fb0a212d84318acaea304'),
    'http2': ('http2-0.5.19-surf.patch', 'be18760ed12188078adfc4685bc3a6e31a3b702a65f6cd931943c97fd6731ba3'),
}


def git(source, *args):
    return subprocess.check_output(['git', '-C', str(source), *args])


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def tree(path):
    result = {}
    for p in sorted(path.rglob('*')):
        if p.is_symlink():
            raise ValueError(f'Unexpected source link: {p}')
        if p.is_file():
            result[p.relative_to(path).as_posix()] = sha(p)
    return result


def inline(value):
    if isinstance(value, dict):
        return '{' + ', '.join(json.dumps(k) + ' = ' + inline(v) for k, v in value.items()) + '}'
    if isinstance(value, list):
        return '[' + ', '.join(inline(v) for v in value) + ']'
    if isinstance(value, (str, int, float, bool)):
        return json.dumps(value, ensure_ascii=True)
    raise ValueError(f'Unsupported TOML value: {type(value)}')


def dump(value):
    result = '\n'.join(json.dumps(k) + ' = ' + inline(v) for k, v in value.items()) + '\n'
    assert tomllib.loads(result) == value
    return result


def inherited(value, workspace):
    if not isinstance(value, dict) or not value.get('workspace'):
        return copy.deepcopy(value)
    result = copy.deepcopy(workspace)
    extra = {k: v for k, v in value.items() if k != 'workspace'}
    if isinstance(result, str):
        result = {'version': result}
    if 'features' in extra:
        extra['features'] = list(dict.fromkeys(result.get('features', []) + extra['features']))
    result.update(extra)
    return result


def source_name(old):
    if old in ['btls', 'btls-sys', 'tokio-btls']:
        return 'btls'
    if old in ['wreq-proto', 'wreq-rt']:
        return 'wreq-proto'
    return old


def rewrite(manifest, workspace, old):
    d = copy.deepcopy(manifest)
    p = d['package']
    for key, value in list(p.items()):
        if isinstance(value, dict) and value.get('workspace'):
            p[key] = copy.deepcopy(workspace['package'][key])
    assert p['name'] == old and p['version'] == UPSTREAM_VERSIONS[old]
    upstream_repository = p['repository']
    p['name'] = 'turbo-surf-' + old
    p['version'] = PACKAGES[old]
    p['repository'] = 'https://github.com/miaskiewicz/turbo-surf'
    p['description'] = 'Reviewed turbo-surf distribution of ' + old + ': ' + p['description']
    p.setdefault('metadata', {})['turbo-surf-upstream'] = {
        'name': old, 'version': UPSTREAM_VERSIONS[old], 'repository': upstream_repository,
        'source-revision': PINS[source_name(old)][1],
    }
    if 'include' in p:
        p['include'] += ['/TURBO_SURF_UPSTREAM.json']
    d.setdefault('lib', {})['name'] = old.replace('-', '_')
    sections = [d] + list(d.get('target', {}).values())
    for section in sections:
        for category in ['dependencies', 'dev-dependencies', 'build-dependencies']:
            for alias, value in list(section.get(category, {}).items()):
                value = inherited(value, workspace.get('dependencies', {}).get(alias))
                package = value.get('package', alias) if isinstance(value, dict) else alias
                if package == old:
                    # Drop a self dev-dependency (upstream `path = "."`, used only
                    # by this crate's own tests/benches). A path-only self
                    # reference cannot be expressed as a registry requirement in
                    # the staged source, and pinning `=X` to the crate's own
                    # not-yet-published version makes `cargo publish` resolve it
                    # from the registry and fail. It is not part of the published
                    # API (consumers never build the crate's tests), so remove it.
                    del section[category][alias]
                    continue
                if package in PACKAGES:
                    if isinstance(value, str):
                        value = {'version': value}
                    value.update(package='turbo-surf-' + package, version='=' + PACKAGES[package],
                                 path='../turbo-surf-' + package)
                section[category][alias] = value
    if old == 'wreq-util':
        features = d['features']
        if (features.get('default') != ['emulation'] or
                features.get('tokio-rt') != ['wreq/tokio-rt'] or
                features.get('compio-rt') != ['wreq/compio-rt'] or
                d['dependencies']['wreq'].get('default-features') is not False):
            raise ValueError('Upstream wreq-util runtime policy changed; review default forwarding')
        # Standalone defaults need a connector runtime; embedders can still
        # disable defaults and select the existing compio-rt feature instead.
        features['default'].append('tokio-rt')
    for key in ['patch', 'workspace', 'profile']:
        d.pop(key, None)
    return d


def export(source, revision, destination, paths=None):
    destination.mkdir(parents=True)
    with tempfile.TemporaryFile() as stream:
        subprocess.run(['git', '-C', str(source), 'archive', revision, '--', *(paths or [])],
                       stdout=stream, check=True)
        stream.seek(0)
        with tarfile.open(fileobj=stream) as archive:
            for member in archive.getmembers():
                if not (member.isdir() or member.isfile() or member.issym() or member.islnk()):
                    raise ValueError(f'Unexpected Git archive member: {member.name}')
                if member.name.startswith('/') or '..' in Path(member.name).parts:
                    raise ValueError(f'Escaping Git archive member: {member.name}')
                if member.issym() or member.islnk():
                    joined = posixpath.normpath(posixpath.join(posixpath.dirname(member.name), member.linkname)) if member.issym() else posixpath.normpath(member.linkname)
                    if joined.startswith('../') or joined.startswith('/') or joined == '..':
                        raise ValueError(f'Escaping Git archive link: {member.name}')
            archive.extractall(destination, filter='data')


def matches(path, patterns):
    for pattern in patterns:
        variants = [pattern.lstrip('/')]
        while '**/' in variants[-1]:
            variants.append(variants[-1].replace('**/', '', 1))
        if any(fnmatch.fnmatchcase(path, variant) for variant in variants):
            return True
    return False


def find_source(cargo_home, name, revision):
    candidates = list((cargo_home / 'git/checkouts').glob(name + '-*/*'))
    for path in candidates:
        if (path / 'Cargo.toml').is_file() and git(path, 'rev-parse', 'HEAD').decode().strip() == revision:
            return path
    raise ValueError(f'Exact {name} Git checkout missing: {revision}; provide --{name}')


def fetch_sources(destination, cargo_home):
    destination = destination.resolve()
    if destination == cargo_home.resolve() or cargo_home.resolve() in destination.parents:
        raise ValueError('Source acquisition must not write into Cargo home')
    if destination.exists():
        raise ValueError('Refusing to overwrite existing source acquisition directory')
    destination.mkdir(parents=True)
    result = {}
    for name, (repository, revision) in PINS.items():
        target = destination / name
        subprocess.run(['git', 'init', '--quiet', str(target)], check=True)
        subprocess.run(['git', '-C', str(target), 'fetch', '--quiet', '--depth=1', repository, revision], check=True)
        subprocess.run(['git', '-C', str(target), 'checkout', '--quiet', '--detach', 'FETCH_HEAD'], check=True)
        result[name] = target
    subprocess.run(['git', '-C', str(result['btls']), 'submodule', 'update', '--init', '--depth=1', '--', 'btls-sys/deps/boringssl'], check=True)
    assert git(result['btls'] / 'btls-sys/deps/boringssl', 'rev-parse', 'HEAD').decode().strip() == BORINGSSL
    return result


def apply_patches(name, target):
    if name not in PATCHES:
        return None
    filename, expected = PATCHES[name]
    patch = ROOT / 'patches' / filename
    if sha(patch) != expected:
        raise ValueError(f'Transport patch checksum mismatch: {filename}')
    subprocess.run(['git', 'apply', '--check', str(patch)], cwd=target, check=True)
    subprocess.run(['git', 'apply', str(patch)], cwd=target, check=True)
    return {'file': filename, 'sha256': expected}


def prepare(output, sources):
    if output.exists():
        raise ValueError('Refusing to overwrite output; choose a fresh directory')
    for name, source in sources.items():
        assert git(source, 'rev-parse', 'HEAD').decode().strip() == PINS[name][1]
    boringssl = sources['btls'] / 'btls-sys/deps/boringssl'
    assert git(boringssl, 'rev-parse', 'HEAD').decode().strip() == BORINGSSL
    output.mkdir(parents=True)
    receipt = {'scope': 'Prepared sources only; not compiled, published or registry-consumer verified.',
               'sources': {k: {'repository': v[0], 'revision': v[1]} for k, v in PINS.items()},
               'boringsslRevision': BORINGSSL, 'packages': []}
    with tempfile.TemporaryDirectory(prefix='turbo-surf-transport-') as scratch:
        exported = Path(scratch)
        for name, source in sources.items():
            export(source, PINS[name][1], exported / name)
        for old, version in PACKAGES.items():
            source = source_name(old)
            original = exported / source
            if source in ['btls', 'wreq-proto']:
                original = original / old
            target = output / 'packages' / ('turbo-surf-' + old)
            shutil.copytree(original, target)
            if old == 'btls-sys':
                include = tomllib.loads((target / 'Cargo.toml').read_text())['package']['include']
                names = git(boringssl, 'ls-tree', '-r', '--name-only', BORINGSSL).decode().splitlines()
                selected = [name for name in names if matches('deps/boringssl/' + name, include)]
                native = target / 'deps/boringssl'
                if native.exists():
                    native.rmdir()  # Git archives contain the empty submodule entry only.
                export(boringssl, BORINGSSL, native, selected)
                assert (native / 'LICENSE').is_file() and (native / 'CMakeLists.txt').is_file()
            before = tree(target)
            patch = apply_patches(old, target)
            patched = tree(target)
            parsed = tomllib.loads((target / 'Cargo.toml').read_text())
            source_workspace = {}
            if source in ['btls', 'wreq-proto']:
                source_workspace = tomllib.loads((exported / source / 'Cargo.toml').read_text())['workspace']
            final = rewrite(parsed, source_workspace, old)
            (target / 'Cargo.toml').write_text(dump(final))
            provenance = {'upstream': old, 'version': version, 'source': final['package']['metadata']['turbo-surf-upstream']}
            if patch is not None:
                provenance['patch'] = patch
            if old == 'btls-sys':
                provenance['boringsslRevision'] = BORINGSSL
            (target / 'TURBO_SURF_UPSTREAM.json').write_text(json.dumps(provenance, indent=2) + '\n')
            after = tree(target)
            changed = [k for k in patched if patched[k] != after[k]]
            assert changed == ['Cargo.toml'], changed
            assert set(after) - set(patched) == {'TURBO_SURF_UPSTREAM.json'}
            receipt['packages'].append({'name': 'turbo-surf-' + old, 'version': version,
                                       'inputFiles': before, 'patch': patch, 'candidateFiles': after,
                                       'candidateBytes': sum(p.stat().st_size for p in target.rglob('*') if p.is_file())})
    members = ['packages/turbo-surf-' + name for name in PACKAGES]
    (output / 'Cargo.toml').write_text('[workspace]\nresolver = "2"\nmembers = ' + json.dumps(members) + '\n')
    (output / 'prepared-source-identity.json').write_text(json.dumps(receipt, indent=2) + '\n')
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--cargo-home', type=Path, default=Path.home() / '.cargo')
    parser.add_argument('--fetch-sources', type=Path)
    for name in PINS:
        parser.add_argument('--' + name, type=Path)
    args = parser.parse_args()
    if args.fetch_sources:
        if any(getattr(args, name.replace('-', '_')) for name in PINS):
            parser.error('--fetch-sources cannot be combined with source checkout overrides')
        sources = fetch_sources(args.fetch_sources, args.cargo_home)
    else:
        sources = {name: getattr(args, name.replace('-', '_')) or find_source(args.cargo_home, name, pin[1])
                   for name, pin in PINS.items()}
    receipt = prepare(args.output, sources)
    print(json.dumps({'packages': len(receipt['packages']), 'sourceOnly': True,
                      'candidateBytes': sum(p['candidateBytes'] for p in receipt['packages'])}))


if __name__ == '__main__':
    main()
