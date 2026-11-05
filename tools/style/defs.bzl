"""Package-local formatting commands and read-only style tests."""

load("@rules_multirun//:defs.bzl", "multirun")

def _quote(value):
    return "'" + value.replace("'", "'\"'\"'") + "'"

def _style_impl(ctx):
    sources = ctx.files.srcs
    if not sources:
        fail("A style target must declare at least one source")
    for source in sources:
        if not source.is_source or source.owner.workspace_name:
            fail("Style targets only accept repository-owned source files: " + source.path)
    tool = ctx.file.tool
    config = ctx.file.config
    prefix = "style/" + ctx.label.package + "/" + ctx.label.name + "/"
    links = {prefix + "tool": tool, prefix + "config": config}
    for source in sources:
        links[prefix + "sources/" + source.short_path] = source
    runfiles = ctx.runfiles(
        files = ctx.files.data,
        root_symlinks = links,
    )
    script = ctx.actions.declare_file(ctx.label.name + ".sh")
    lines = [
        "#!/bin/bash",
        "set -euo pipefail",
        'runfiles="${RUNFILES_DIR:-$0.runfiles}"',
        'tool="$runfiles/"' + _quote(prefix + "tool"),
        'config="$runfiles/"' + _quote(prefix + "config"),
    ]
    if ctx.attr.fix:
        lines.append('cd "${BUILD_WORKSPACE_DIRECTORY:?Use bazel run for formatting}"')
        paths = [_quote(source.short_path) for source in sources]
    else:
        paths = ['"$runfiles/"' + _quote(prefix + "sources/" + source.short_path) for source in sources]
    arguments = " ".join([_quote(arg) for arg in ctx.attr.arguments])
    lines.append('exec "$tool" ' + arguments + ' "$config" ' + " ".join(paths))
    ctx.actions.write(script, "\n".join(lines) + "\n", is_executable = True)
    return [DefaultInfo(executable = script, runfiles = runfiles)]

_ATTRS = {
    "srcs": attr.label_list(allow_files = True, mandatory = True),
    "tool": attr.label(allow_single_file = True, mandatory = True),
    "config": attr.label(allow_single_file = True, mandatory = True),
    "data": attr.label_list(allow_files = True),
    "arguments": attr.string_list(mandatory = True),
    "fix": attr.bool(),
}

_style_test = rule(implementation = _style_impl, attrs = _ATTRS, test = True)
_style_binary = rule(implementation = _style_impl, attrs = _ATTRS, executable = True)

def swift_style(name, srcs, deps = []):
    """Declare Swift formatting and strict lint, including compiler dependencies.

    Args:
        name: Prefix for the Swift check and suffix for its formatter.
        srcs: Explicit Swift source files.
        deps: Swift compilation targets to build before linting.
    """
    common = dict(
        srcs = srcs,
        tool = "@apple_format//:swift-format",
        config = "//tools/style:swift-format.json",
        data = ["@apple_format//:identity.txt"],
    )
    _style_binary(
        name = "format_" + name,
        arguments = ["format", "--in-place", "--follow-symlinks", "--configuration"],
        fix = True,
        **common
    )
    common["data"] += deps
    _style_test(
        name = name + "_check",
        arguments = ["lint", "--strict", "--follow-symlinks", "--configuration"],
        size = "small",
        **common
    )

def package_style(name = "format", formatters = [], checks = []):
    """Declare package :format and :lint, including its Bazel/Starlark files.

    Args:
        name: Name of the package formatting command.
        formatters: Additional runnable formatting targets in this package.
        checks: Additional test targets in this package.
    """
    common = dict(
        srcs = native.glob(["BUILD", "WORKSPACE", "*.bazel", "*.bzl"], allow_empty = True),
        tool = "@nix_buildtools//:bin/buildifier",
        config = "//tools/style:buildifier.json",
    )
    _style_binary(name = "format_bazel", arguments = ["-mode=fix", "-lint=off", "-config"], fix = True, **common)

    # Lint also checks formatting; keep the format-only check available on demand.
    _style_test(name = "bazel_format_check", arguments = ["-mode=check", "-lint=off", "-config"], size = "small", tags = ["manual"], **common)
    _style_test(name = "bazel_lint_check", arguments = ["-mode=check", "-lint=warn", "-config"], size = "small", **common)
    multirun(name = name, commands = [":format_bazel"] + formatters, visibility = ["//visibility:public"])
    native.test_suite(name = "lint", tests = [":bazel_lint_check"] + checks, visibility = ["//visibility:public"])
