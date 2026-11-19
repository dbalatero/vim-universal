#!/bin/bash
set -euo pipefail

runfiles="${RUNFILES_DIR:-$0.runfiles}"
archive="$runfiles/macos_app_archive"
app_dir=$(mktemp -d "${TMPDIR:-/tmp}/vim-universal.XXXXXX")
trap 'rm -rf "$app_dir"' EXIT

/usr/bin/ditto -x -k "$archive" "$app_dir"

bundle_name="%bundle_name%"
app="$app_dir/$bundle_name.app"

if [[ "$bundle_name" == "VimUniversal" && -n "${VIM_UNIVERSAL_SIGNING_IDENTITY:-}" ]]; then
  /usr/bin/codesign --force --sign "$VIM_UNIVERSAL_SIGNING_IDENTITY" "$app"
fi

# Launch in the terminal's foreground process group so Ctrl-C reaches the app.
executable=$(/usr/bin/plutil -extract CFBundleExecutable raw "$app/Contents/Info.plist")
"$app/Contents/MacOS/$executable" "$@"
