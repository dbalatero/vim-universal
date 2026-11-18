# vim-universal

## Development

Pre-requisites:

- Install XCode from the App Store before running this repo, to `/Applications/XCode.app`
- Install `direnv`
    - Hook `direnv` into your shell
- Install `nix`
- Install `devenv`

Once you have these set up, running `direnv allow` should bootstrap all the tooling from `devenv.nix`.

See [Rust toolchain setup](tools/rust/README.md) for how devenv and Bazel share Rust, and how to inspect the selected toolchain.

### Editing Rust and Swift

Open the editor from the direnv-enabled project shell. The existing development
environment prepares the language servers' standard project files automatically:

- **Rust:** `rules_rust` generates `rust-project.json` from the workspace's Bazel
  targets. Its flycheck helper supplies Bazel/rustc and Clippy diagnostics
  on save. rust-analyzer discovers this file without editor-specific settings.
- **Swift:** devenv writes `.bsp/sourcekit.json`, pointing SourceKit-LSP at the
  pinned `sourcekit-bazel-bsp` adapter and the macOS application and bridge-test targets. The
  adapter discovers Swift compiler arguments and the C module from Bazel.

Use your editor's usual rust-analyzer and SourceKit-LSP support (for example,
Neovim's LSP configuration or VS Code's Rust Analyzer and Swift extensions).
No personal editor configuration is modified. Existing formatter settings remain
in effect; the development shell supplies the pinned Rust tools and selected Xcode.

Rust editor setup runs automatically on shell entry when a saved SHA-256 hash
of build definitions, dependency locks, Nix configuration, or the setup script
changes. Unchanged inputs and existing outputs skip all Bazel commands. Ordinary
Rust source edits do not trigger setup. Build-file changes trigger direnv reloads
at the next shell prompt; directory watches also detect added/deleted build files.
Generated directories are excluded. Changed inputs can still make reload wait for
Bazel; successful setup saves the hash, and failed setup is retried next time.

After adding a Rust source file, declare it in its Bazel target (and Rust module
where needed), then return to the shell prompt to refresh metadata. SourceKit's
adapter discovers its build settings on connection. Restart the language server
if the editor still shows old data. To force a refresh, including after external
Bazel cache cleanup or changes to configuration outside this repository, run:

```sh
just editor-setup
```

Generated files and the hash cache are local and ignored by Git. Missing Rust
project metadata or editor helpers trigger setup again. The latest setup output
is in `.devenv/rust-analyzer.log`; failures are also printed in the shell.

Validated with rust-analyzer 1.99.1, Xcode 27.2's SourceKit-LSP (Swift 6.4.2),
sourcekit-bazel-bsp 0.8.3, and Neovim 0.13 nightly. Checks cover completion, hover,
definition navigation, type errors appearing and clearing, and fresh editor
sessions. Swift navigation reaches `crates/core/include/VimUniversalCoreFFI.h`;
navigation into the Rust implementation is not provided.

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
and a 100-column limit in [.swift-format](.swift-format).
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
bazel aquery 'mnemonic("SwiftCompile", //apps/macos:macos_app)' --output=text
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

The run target opens the built app through macOS Launch Services, bringing its
window forward. Each run launches a fresh instance and waits until it quits;
closing the last sample window quits the app. The application bundle target is
`//apps/macos:macos_app`, also used by the Swift language server.

### Swift build organization

The `VimUniversalBridge` module (`//apps/macos:bridge`) contains the Swift
wrappers around the Rust C ABI. Add wrapper files to `BRIDGE_SOURCES` and tests
to `BRIDGE_TEST_SOURCES` in `apps/macos/BUILD.bazel`; these lists also feed the
style checks. Files share a module rather than requiring a library per file.
The app depends on the bridge, and SourceKit covers both the app and its tests.

Run all bridge tests with `bazel test //apps/macos:bridge_test`. After changing
the generated SourceKit configuration, reload the dev environment and restart
SourceKit-LSP so it reconnects with the new targets.
