# List available development commands.
default:
    @just --list

# Build the macOS app.
build:
    bazel build //apps/macos

# Build and launch the macOS app.
run:
    bazel run //apps/macos

fixture:
    bazel run //apps/macos-test-app

tail:
    log stream --level debug --style ndjson --predicate 'subsystem == "com.balatero.VimUniversal"' | \
        jq --unbuffered -Rr 'fromjson? | select(.eventMessage != null) | "\(.timestamp) \(.processImagePath | split("/") | last)[\(.processID)] [\(.category)] \(.eventMessage)"'

# Run tests, excluding package lint suites and standalone formatting checks.
test:
    #!/usr/bin/env bash
    set -euo pipefail
    set -f
    # Split query output into labels, with filename expansion disabled.
    targets=( $(bazel query 'tests(//...) except tests(filter(":lint$", //...)) except filter(":bazel_format_check$", //...)' --output=label) )
    if (( ${#targets[@]} == 0 )); then
        echo "No test targets found."
        exit 0
    fi
    bazel test "${targets[@]}"

# Fix formatting in every package exposing a :format target.
fmt:
    #!/usr/bin/env bash
    set -euo pipefail
    targets=$(bazel query 'filter(":format$", //...)' --output=label)
    if [[ -z "$targets" ]]; then
        echo "No formatting targets found."
        exit 0
    fi
    while IFS= read -r target; do
        bazel run "$target"
    done <<< "$targets"

# Run every package's lint suite, including formatting checks.
lint:
    #!/usr/bin/env bash
    set -euo pipefail
    set -f
    # Split query output into labels, with filename expansion disabled.
    targets=( $(bazel query 'filter(":lint$", //...)' --output=label) )
    if (( ${#targets[@]} == 0 )); then
        echo "No lint targets found."
        exit 0
    fi
    bazel test "${targets[@]}"

# Build the app and run all tests and quality checks without changing source.
check: build
    bazel test //...

# Force regeneration of Rust editor helpers and project metadata.
editor-setup:
    python3 tools/rust/editor_setup.py --force

doc-review doc:
    npx @henryavila/mdprobe "{{doc}}"
