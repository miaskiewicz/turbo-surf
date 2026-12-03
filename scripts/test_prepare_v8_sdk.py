import hashlib
import importlib.util
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('sdk', Path(__file__).with_name('prepare-v8-sdk.py'))
sdk = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sdk)
TARGET = 'aarch64-apple-darwin'


def bundle(path, *, manifest=None, extra=()):
    files = {'librusty_v8.a': b'compiled v8', 'src_binding.rs': b'pub fn v8() {}'}
    data = {'schema': 1, 'target': TARGET, 'variant': 'simdutf',
            'identity': {'package': 'turbo-dom-v8', 'version': sdk.VERSION},
            'archive': 'librusty_v8.a', 'binding': 'src_binding.rs',
            'archiveSha256': hashlib.sha256(files['librusty_v8.a']).hexdigest(),
            'bindingSha256': hashlib.sha256(files['src_binding.rs']).hexdigest()}
    data.update(manifest or {})
    files['sdk.json'] = json.dumps(data).encode()
    with tarfile.open(path, 'w:gz') as archive:
        for name, value in list(files.items()) + list(extra):
            info = tarfile.TarInfo(name)
            info.size = len(value)
            archive.addfile(info, io.BytesIO(value))
    return sdk.digest(path)


class SDKTests(unittest.TestCase):
    def test_exact_components_and_exports(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp); path = root / 'sdk.tar.gz'; expected = bundle(path)
            env = sdk.install(path, TARGET, root / 'out', expected)
            self.assertEqual(Path(env['RUSTY_V8_ARCHIVE']).read_bytes(), b'compiled v8')
            self.assertEqual(Path(env['RUSTY_V8_SRC_BINDING_PATH']).read_bytes(), b'pub fn v8() {}')
            self.assertEqual(env['RUSTY_V8_ARCHIVE_SHA256'], hashlib.sha256(b'compiled v8').hexdigest())
            self.assertEqual(env['RUSTY_V8_SRC_BINDING_SHA256'], hashlib.sha256(b'pub fn v8() {}').hexdigest())

    def test_bad_bundle_identity_and_components_fail_closed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for index, bad in enumerate([{'schema': 2}, {'target': 'wrong'}, {'variant': 'default'},
                                         {'identity': {'package': 'other', 'version': sdk.VERSION}},
                                         {'identity': {'package': 'turbo-dom-v8', 'version': '1'}},
                                         {'archive': '../escape'}, {'binding': '/tmp/escape'},
                                         {'archiveSha256': '0' * 64}, {'bindingSha256': '0' * 64}]):
                path = root / f'{index}.tar.gz'; pin = bundle(path, manifest=bad)
                with self.assertRaises(ValueError):
                    sdk.install(path, TARGET, root / f'out{index}', pin)
            path = root / 'pin.tar.gz'; bundle(path)
            with self.assertRaisesRegex(ValueError, 'bundle checksum'):
                sdk.install(path, TARGET, root / 'wrong', '0' * 64)

    def test_unsafe_archive_and_duplicate_manifest_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for index, name in enumerate(['../escape', '/absolute', 'other/sdk.json']):
                path = root / f'{index}.tar.gz'; pin = bundle(path, extra=[(name, b'{}')])
                with self.assertRaises(ValueError):
                    sdk.install(path, TARGET, root / f'out{index}', pin)
                self.assertFalse((root / 'escape').exists())

    def test_workflow_download_and_environment(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp); source = root / 'source.tar.gz'; pin = bundle(source)
            env = root / 'environment'
            def download(url, destination):
                self.assertIn(TARGET + '-simdutf.tar.gz', url)
                Path(destination).write_bytes(source.read_bytes())
            with patch.dict(sdk.PINS, {TARGET: pin}), patch.object(sdk.urllib.request, 'urlretrieve', download), \
                    patch.dict('os.environ', {'GITHUB_ENV': str(env)}), \
                    patch('sys.argv', ['prepare-v8-sdk.py', '--target', TARGET, '--directory', str(root / 'dest')]):
                sdk.main()
            self.assertEqual(len(env.read_text().splitlines()), 4)
            self.assertIn('RUSTY_V8_SRC_BINDING_SHA256=', env.read_text())

    def test_missing_environment_and_newline_path_are_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp); source = root / 'source.tar.gz'; pin = bundle(source)
            def download(_url, destination):
                Path(destination).write_bytes(source.read_bytes())
            with patch.dict(sdk.PINS, {TARGET: pin}), patch.object(sdk.urllib.request, 'urlretrieve', download), \
                    patch.dict('os.environ', {}, clear=True), \
                    patch('sys.argv', ['prepare-v8-sdk.py', '--target', TARGET, '--directory', str(root / 'noenv')]):
                with self.assertRaisesRegex(ValueError, 'GITHUB_ENV'):
                    sdk.main()
            env = root / 'env'
            with patch.dict(sdk.PINS, {TARGET: pin}), patch.object(sdk.urllib.request, 'urlretrieve', download), \
                    patch.dict('os.environ', {'GITHUB_ENV': str(env)}), \
                    patch('sys.argv', ['prepare-v8-sdk.py', '--target', TARGET, '--directory', str(root / 'bad\nname')]):
                with self.assertRaisesRegex(ValueError, 'newline'):
                    sdk.main()
            self.assertFalse(env.exists())

    def test_cli_entrypoint_exposes_help(self):
        import contextlib
        import runpy
        with patch('sys.argv', ['prepare-v8-sdk.py', '--help']), contextlib.redirect_stdout(io.StringIO()) as out:
            with self.assertRaises(SystemExit) as result:
                runpy.run_path(str(Path(__file__).with_name('prepare-v8-sdk.py')), run_name='__main__')
        self.assertEqual(result.exception.code, 0)
        self.assertIn('--target', out.getvalue())

    def test_build_workflows_pin_all_supported_platforms(self):
        root = Path(__file__).resolve().parent.parent
        release = (root / '.github/workflows/release.yml').read_text()
        for target in sdk.PINS:
            self.assertIn('target: ' + target, release)
        self.assertIn('scripts/prepare-v8-sdk.py --target "${{ matrix.target }}"', release)
        python_release = (root / '.github/workflows/release-py.yml').read_text()
        for target in sdk.PINS:
            self.assertIn('rust_target: ' + target, python_release)
        self.assertIn('before-script-linux:', python_release)
        self.assertIn('. /tmp/turbo-surf-v8.env', python_release)
        self.assertIn('prepare-v8-sdk.py --target x86_64-unknown-linux-gnu', python_release)
        crates = (root / '.github/workflows/rust-crates-publish.yml').read_text()
        self.assertIn('prepare-v8-sdk.py --target x86_64-unknown-linux-gnu', crates)
        ci = (root / '.github/workflows/ci.yml').read_text()
        for job, end in [('build', 'test-rust'), ('test-rust', 'test-playwright'),
                         ('test-playwright', 'coverage-shard'), ('coverage-shard', 'coverage')]:
            section = ci.split('  ' + job + ':\n', 1)[1].split('  ' + end + ':\n', 1)[0]
            self.assertIn('prepare-v8-sdk.py --target x86_64-unknown-linux-gnu', section)


if __name__ == '__main__':
    unittest.main()
