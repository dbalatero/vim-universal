# Rust toolchain

Devenv and Bazel share the Rust 1.99.1 package defined in
[`nix/rust-toolchain.nix`](../../nix/rust-toolchain.nix). Its Nixpkgs and
rust-overlay inputs are pinned by [`devenv.lock`](../../devenv.lock).

Bazel uses `rules_nixpkgs_core` 0.14.0 to import that package and
`rules_rust` 0.56.0 for Rust build rules. Default compiler downloads
from `rules_rust` are disabled.

The registered toolchain runs on and targets Apple Silicon macOS
(`aarch64-apple-darwin`).

To inspect Bazel's selected compiler, companion tools, and standard library,
run these commands from the repository root:

```sh
bazel build //tools/rust:inspect \
  --platforms=//tools/rust:apple_silicon \
  --toolchain_resolution_debug='.*rules_rust.*'

cat bazel-bin/tools/rust/inspect.txt
```

This checks toolchain registration and selection. Rust compilation
and linking are verified separately.
