# vim-universal

A prototype for using Vim motions in macOS text fields.

## Run it

Install Xcode in `/Applications/Xcode.app` and open it once to
finish setup. Install Nix, devenv, and direnv, then enable the
direnv hook in your shell.

From the repo root, load the dev tools and launch the app:

```sh
direnv allow
just run
```

## Development

- `just fixture` opens the [text field test app](apps/macos-test-app/README.md).
- `just fmt` formats the code.
- `just check` builds the app and runs all tests and lint checks.
- `just` lists the other commands.

Launch your editor from the project shell for Rust and Swift
language support. If Rust diagnostics go stale, run `just editor-setup`.
