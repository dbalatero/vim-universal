# vim-universal

## Development

Pre-requisites:

- Install XCode from the App Store before running this repo, to `/Applications/XCode.app`
- Install `direnv`
    - Hook `direnv` into your shell
- Install `nix`

Once you have these set up, running `direnv allow` should bootstrap all the tooling from `flake.nix` + `devenv.nix`.

See [Rust toolchain setup](tools/rust/README.md) for how devenv and Bazel share Rust, and how to inspect the selected toolchain.

### Rust formatting and linting

```sh
bazel run //crates/core:format  # Fix formatting
bazel test //crates/core:lint   # Check formatting and Clippy without editing files
```

### Apple toolchain

Apple toolchain recorded on macOS 27.2 (26B123):

- Xcode 27.2 (27B52), macOS SDK 27.2
- Apple Swift 6.4.2 (`swiftlang-6.4.2.1.9 clang-2100.4.1.1`)
- swift-format 6.4.4
- SourceKit-LSP bundled with Xcode 27.2

#### Verify the toolchain

With the direnv environment loaded, inspect the selected system Xcode and its
Swift compiler and macOS SDK:

```bash
/usr/bin/xcode-select -p
/usr/bin/xcrun --find swiftc
/usr/bin/xcrun swiftc --version
/usr/bin/xcrun --sdk macosx --show-sdk-path
/usr/bin/xcrun --sdk macosx --show-sdk-version
```

The developer directory, compiler, and SDK paths should point into
`/Applications/Xcode.app`, rather than a Nix-provided SDK.

To verify the configuration used by Bazel's Swift compilation action:

```bash
bazel aquery 'mnemonic("SwiftCompile", //apps/macos:macos)' --output=text
```

Check `XCODE_VERSION_OVERRIDE` and `APPLE_SDK_VERSION_OVERRIDE` for the selected
Xcode and SDK versions. The `-target` argument identifies the architecture and
minimum macOS deployment version; `-swift-version` identifies the Swift language
mode, which is separate from the compiler version. Bazel may display SDK and
developer-directory placeholders instead of absolute paths in this action.

### Building the Mac app

To build and run the macOS app:

```bash
bazel build //apps/macos
bazel run //apps/macos
```
