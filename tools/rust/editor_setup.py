"""Refresh Bazel's Rust editor metadata only when its inputs change."""

import argparse
import fcntl
import hashlib
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
OUTPUTS = (
    "rust-project.json",
    ".rules_rust_analyzer/bazel_info.json",
    ".rules_rust_analyzer/user_config.json",
    ".rules_rust_analyzer/flycheck.exe",
    ".rules_rust_analyzer/discover_bazel_rust_project.exe",
)


def inputs(root):
    """Return metadata inputs and directories to watch for additions/removals."""
    files, directories = [], []
    for directory, children, names in os.walk(root):
        children[:] = sorted(
            name for name in children
            if not name.startswith((".", "bazel-"))
            and name not in ("target", "__pycache__")
            and not (Path(directory) / name).is_symlink()
        )
        directories.append(Path(directory).relative_to(root))
        for name in sorted(names):
            path = (Path(directory) / name).relative_to(root)
            if (
                name in ("BUILD", "BUILD.bazel", "MODULE.bazel", "MODULE.bazel.lock",
                         ".bazelrc", "Cargo.toml", "Cargo.lock", "devenv.lock",
                         "devenv.yaml", "rustfmt.toml")
                or name.endswith((".bzl", ".nix"))
                or path == Path("tools/rust/editor_setup.py")
            ):
                files.append(path)
    return sorted(files), directories


def fingerprint(root):
    digest = hashlib.sha256()
    for path in inputs(root)[0]:
        content = (root / path).read_bytes()
        digest.update(os.fsencode(path) + b"\0")
        digest.update(str(len(content)).encode() + b"\0" + content)
    return digest.hexdigest()


def refresh(root, force=False):
    state = root / ".devenv"
    state.mkdir(exist_ok=True)
    with (state / "rust-editor.lock").open("w") as lock:
        # Two shells must not run setup or publish cache state concurrently.
        fcntl.flock(lock, fcntl.LOCK_EX)
        stamp = state / "rust-editor.sha256"
        before = fingerprint(root)
        if (not force and stamp.exists() and stamp.read_text().strip() == before
                and all((root / path).is_file() for path in OUTPUTS)):
            return
        # A failed forced refresh must invalidate even a previously valid stamp.
        stamp.unlink(missing_ok=True)
        print("Refreshing Rust editor metadata…", file=sys.stderr)
        log_path = state / "rust-analyzer.log"
        with log_path.open("w") as log:
            try:
                output_base = subprocess.check_output(
                    ["bazel", "info", "output_base"], cwd=root, stderr=log, text=True
                ).strip()
                for command in (
                    ["bazel", "run", "@rules_rust//tools/rust_analyzer:setup", "--",
                     "--skip-rustfmt", "--clippy", "--output-base", output_base, "print"],
                    ["bazel", "run", "@rules_rust//tools/rust_analyzer:gen_rust_project",
                     "--", "//..."],
                ):
                    subprocess.run(command, cwd=root, stdout=log, stderr=log, check=True)
            except (subprocess.CalledProcessError, OSError):
                log.flush()
                print(log_path.read_text(), file=sys.stderr)
                raise
        if not all((root / path).is_file() for path in OUTPUTS):
            raise RuntimeError("Rust editor setup did not create all expected outputs")
        # If inputs changed during generation, leave setup dirty for the next run.
        if fingerprint(root) == before:
            temporary = stamp.with_suffix(".tmp")
            temporary.write_text(before + "\n")
            temporary.replace(stamp)
        else:
            print("Inputs changed during setup; refresh will retry next time.", file=sys.stderr)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--force", action="store_true")
    parser.add_argument("--watch-paths", action="store_true")
    args = parser.parse_args()
    if args.watch_paths:
        files, directories = inputs(ROOT)
        for path in files + directories:
            sys.stdout.buffer.write(os.fsencode(path) + b"\0")
    else:
        refresh(ROOT, args.force)


if __name__ == "__main__":
    main()
