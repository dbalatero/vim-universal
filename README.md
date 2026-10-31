# vim-universal

## Development

Pre-requisites:

- Install XCode from the App Store before running this repo, to `/Applications/XCode.app`
- Install `direnv`
    - Hook `direnv` into your shell
- Install `nix`

Once you have these set up, running `direnv allow` should bootstrap all the tooling from `flake.nix` + `devenv.nix`.

See [Rust toolchain setup](tools/rust/README.md) for how devenv and
Bazel share Rust, and how to inspect the selected toolchain.

### Apple toolchain

Apple toolchain recorded on macOS 27.2 (26B123):

- Xcode 27.2 (27B52), macOS SDK 27.2
- Apple Swift 6.4.2 (`swiftlang-6.4.2.1.9 clang-2100.4.1.1`)
- swift-format 6.4.4
- SourceKit-LSP bundled with Xcode 27.2
