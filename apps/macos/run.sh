#!/bin/bash
set -euo pipefail

runfiles="${RUNFILES_DIR:-$0.runfiles}"
archive="$runfiles/macos_app_archive"
app_dir=$(mktemp -d "${TMPDIR:-/tmp}/vim-universal.XXXXXX")
trap 'rm -rf "$app_dir"' EXIT

/usr/bin/ditto -x -k "$archive" "$app_dir"
# Use Launch Services to focus the app. Wait before removing its bundle.
# A fresh instance runs this build, even if an older build is still open.
/usr/bin/open -n -W "$app_dir/%bundle_name%.app" --args "$@"
