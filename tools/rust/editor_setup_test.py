"""Run with: python3 -m unittest discover -s tools/rust -p '*_test.py'."""

from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import editor_setup


class EditorSetupTests(unittest.TestCase):
    def setUp(self):
        self.workspace = tempfile.TemporaryDirectory()
        self.addCleanup(self.workspace.cleanup)
        self.root = Path(self.workspace.name)
        (self.root / 'BUILD.bazel').write_text('initial')
        for output in editor_setup.OUTPUTS:
            path = self.root / output
            path.parent.mkdir(parents=True, exist_ok=True)
            path.touch()

    def refresh(self, **kwargs):
        with patch('editor_setup.subprocess.check_output', return_value='/output\n') as info:
            with patch('editor_setup.subprocess.run') as run:
                editor_setup.refresh(self.root, **kwargs)
                return info.call_count, run.call_count

    def test_warm_refresh_and_force(self):
        self.assertEqual(self.refresh(), (1, 2))
        self.assertEqual(self.refresh(), (0, 0))
        self.assertEqual(self.refresh(force=True), (1, 2))

    def test_changed_added_deleted_and_renamed_inputs(self):
        self.refresh()
        path = self.root / 'BUILD.bazel'
        path.write_text('changed')
        self.assertEqual(self.refresh(), (1, 2))
        extra = self.root / 'extra.bzl'
        extra.write_text('extra')
        self.assertEqual(self.refresh(), (1, 2))
        extra.rename(self.root / 'renamed.bzl')
        self.assertEqual(self.refresh(), (1, 2))
        (self.root / 'renamed.bzl').unlink()
        self.assertEqual(self.refresh(), (1, 2))

    def test_source_and_generated_changes_are_ignored(self):
        self.refresh()
        (self.root / 'lib.rs').write_text('ordinary edit')
        for name in ('target', '.devenv', 'bazel-out'):
            directory = self.root / name
            directory.mkdir(exist_ok=True)
            (directory / 'BUILD.bazel').write_text('generated')
        self.assertEqual(self.refresh(), (0, 0))

    def test_watch_paths_include_new_directories_and_exclude_generated_trees(self):
        (self.root / 'new_package').mkdir()
        (self.root / 'target').mkdir()
        (self.root / 'target' / 'BUILD.bazel').touch()
        files, directories = editor_setup.inputs(self.root)
        self.assertIn(Path('new_package'), directories)
        self.assertIn(Path('BUILD.bazel'), files)
        self.assertNotIn(Path('target'), directories)
        self.assertNotIn(Path('target/BUILD.bazel'), files)

    def test_missing_output_retries_and_does_not_cache(self):
        self.refresh()
        (self.root / editor_setup.OUTPUTS[0]).unlink()
        with self.assertRaises(RuntimeError):
            self.refresh()
        self.assertFalse((self.root / '.devenv/rust-editor.sha256').exists())

    def test_failure_invalidates_stamp_and_retries(self):
        self.refresh()
        with patch('editor_setup.subprocess.check_output', return_value='/output\n'):
            with patch('editor_setup.subprocess.run', side_effect=subprocess.CalledProcessError(1, 'bazel')):
                with self.assertRaises(subprocess.CalledProcessError):
                    editor_setup.refresh(self.root, force=True)
        self.assertEqual(self.refresh(), (1, 2))

    def test_inputs_changed_during_setup_are_not_cached(self):
        with patch('editor_setup.subprocess.check_output', return_value='/output\n'):
            with patch('editor_setup.subprocess.run', side_effect=lambda *a, **k: (self.root / 'BUILD.bazel').write_text('changed')):
                editor_setup.refresh(self.root)
        self.assertFalse((self.root / '.devenv/rust-editor.sha256').exists())
        self.assertEqual(self.refresh(), (1, 2))


if __name__ == '__main__':
    unittest.main()
