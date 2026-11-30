import importlib.util
import json
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import unittest
import sys
from unittest.mock import call, patch

ROOT = Path(__file__).resolve().parents[1]

def load(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / 'scripts' / (name + '.py'))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module

release = load('release')
sys.modules['release'] = release
publish = load('publish')

class ReleaseTests(unittest.TestCase):
    def test_current_version(self):
        self.assertRegex(release.version(), r'^\d+\.\d+\.\d+$')
        release.validate_tag('v' + release.version())
        with self.assertRaises(ValueError):
            release.validate_tag('v999.0.0')

    def test_build_defaults_to_versioned_server_output(self):
        with patch.object(sys, 'argv', ['release.py', 'build']), patch.object(release, 'build') as build:
            release.main()
        build.assert_called_once_with(ROOT / 'release-output/server' / ('v' + release.version()), Path('/var/tmp'), None)

    def test_release_requires_clean_tree_main_and_confirmation(self):
        for answers, yes, message in [(['dirty'], True, '提交'), (['', 'topic'], True, 'main'),
                                      (['', 'main'], False, '--yes')]:
            with (self.subTest(message=message),
                  patch.object(release, 'git_output', side_effect=answers),
                  patch.object(release, 'run') as run):
                with self.assertRaisesRegex(ValueError, message):
                    release.release_tag(yes)
                run.assert_not_called()

    def test_release_creates_annotated_tag_and_pushes_atomically(self):
        with (patch.object(release, 'version', return_value='1.2.3'),
              patch.object(release, 'git_output', side_effect=['', 'main', '', '']) as read,
              patch.object(release, 'run') as run, patch('builtins.print')):
            release.release_tag(True)
        self.assertEqual(read.call_args_list, [
            call('status', '--porcelain'), call('branch', '--show-current'), call('tag', '--list', 'v1.2.3'),
            call('ls-remote', '--tags', 'origin', 'refs/tags/v1.2.3')])
        self.assertEqual(run.call_args_list, [
            call(['git', 'tag', '-a', 'v1.2.3', '-m', '发布 PicCove v1.2.3']),
            call(['git', 'push', '--atomic', 'origin', 'HEAD:refs/heads/main', 'refs/tags/v1.2.3'])])

    def test_release_rejects_existing_local_or_remote_tag(self):
        for answers in [['', 'main', 'v1.2.3'], ['', 'main', '', 'abc refs/tags/v1.2.3']]:
            with (self.subTest(answers=answers),
                  patch.object(release, 'git_output', side_effect=answers),
                  patch.object(release, 'run') as run):
                with self.assertRaisesRegex(ValueError, 'tag 已存在'):
                    release.release_tag(True)
                run.assert_not_called()

    def test_run_signals_only_an_interrupted_live_child(self):
        with patch.object(subprocess, 'Popen') as popen, patch.object(release.os, 'killpg') as kill:
            child = popen.return_value
            child.wait.return_value = child.poll.return_value = 0
            release.run(['fixture'])
            child.wait.return_value = child.poll.return_value = 1
            with self.assertRaises(subprocess.CalledProcessError):
                release.run(['fixture'])
            kill.assert_not_called()
            child.poll.return_value = None
            child.wait.side_effect = [KeyboardInterrupt(), 0]
            with self.assertRaises(KeyboardInterrupt):
                release.run(['fixture'])
            kill.assert_called_once_with(child.pid, signal.SIGTERM)

    def test_version_update_all_manifests(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            for name in ['apps/api/Cargo.toml', 'apps/api/Cargo.lock', 'admin/package.json', 'admin/package-lock.json']:
                (root / name).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(ROOT / name, root / name)
            self.assertEqual(release.set_version('1.2.3', root), '1.2.3')
            self.assertEqual(release.version(root), '1.2.3')
            with self.assertRaises(ValueError):
                release.set_version('v1.2.3', root)

    def test_publish_checks_download_before_publishing(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            tag = 'v' + release.version()
            (root / ('piccove-' + tag + '-linux-x86_64.tar.gz')).write_bytes(b'archive')
            (root / 'piccovectl-linux-x86_64').write_bytes(b'cli')
            (root / 'SHA256SUMS').write_text('test fixture')
            (root / 'release.json').write_text(json.dumps({
                'commit': 'abc', 'dirty': False, 'target': 'x86_64-unknown-linux-musl'}))
            calls = []
            def run(command, **kwargs):
                calls.append(command)
                if command[:3] == ['gh', 'release', 'download']:
                    destination = Path(command[command.index('--dir') + 1])
                    for item in root.iterdir():
                        shutil.copy2(item, destination / item.name)
                return type('Result', (), {'returncode': 1, 'stdout': ''})()
            with patch.object(publish.subprocess, 'run', side_effect=run):
                publish.publish(root, tag, 'dovetaill/PicCove', 'abc')
            self.assertEqual(calls[-1][:3], ['gh', 'release', 'edit'])
            def corrupt(command, **kwargs):
                result = run(command, **kwargs)
                if command[:3] == ['gh', 'release', 'download']:
                    (Path(command[command.index('--dir') + 1]) / 'release.json').write_text('corrupt')
                return result
            calls.clear()
            with patch.object(publish.subprocess, 'run', side_effect=corrupt):
                with self.assertRaises(ValueError):
                    publish.publish(root, tag, 'dovetaill/PicCove', 'abc')
            self.assertFalse(any(c[:3] == ['gh', 'release', 'edit'] for c in calls))

    def test_release_docs_whitelist_excludes_site_private_and_audit_docs(self):
        with tempfile.TemporaryDirectory() as folder:
            stage_docs = Path(folder) / 'docs'
            release.copy_release_docs(ROOT, stage_docs)
            self.assertEqual({p.name for p in stage_docs.iterdir()},
                             {'OPERATIONS.md', 'BACKUP.md', 'ANDROID.md', 'DEPLOY.md', 'screenshots'})

if __name__ == '__main__':
    unittest.main()
