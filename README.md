# vim-universal

## Development

Pre-requisites:

- Install XCode from the App Store before running this repo, to `/Applications/XCode.app`
- Install `direnv`
    - Hook `direnv` into your shell
- Install `nix`

Once you have these set up, running `direnv allow` should bootstrap all the tooling from `flake.nix` + `devenv.nix`.

See [Rust toolchain setup](tools/rust/README.md) for how devenv and Bazel share Rust, and how to inspect the selected toolchain.

### Formatting and linting

Each package has `:format` (fix) and `:lint` (read-only checks), including its
Bazel/Starlark files:

```sh
bazel run //apps/macos:format  # Swift + Bazel formatting
bazel test //apps/macos:lint   # Strict Swift style + compiler diagnostics + Bazel
bazel run //crates/core:format # Rust + Bazel formatting
bazel test //crates/core:lint  # Rust formatting + Clippy + Bazel
bazel run //:format           # Root Bazel files
bazel test //...              # All checks and unit tests
```

Swift uses selected Xcode's `swift-format` (6.4.4), with four-space indentation
and a 100-column limit in [swift-format.json](tools/style/swift-format.json).
Buildifier 10.1.0 comes from the devenv Nixpkgs revision pinned in `devenv.lock`;
[buildifier.json](tools/style/buildifier.json) keeps its default lint rules.
Checks declare their tools/configs as inputs. Formatting only visits declared
Swift sources and package-local Bazel/Starlark source files, excluding generated
outputs and external repositories. New packages can call `package_style()` from
`//tools/style:defs.bzl` to adopt the convention.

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
