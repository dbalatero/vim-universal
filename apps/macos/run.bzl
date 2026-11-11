"""Launch a built macOS application through Launch Services."""

load("@rules_apple//apple:providers.bzl", "AppleBundleInfo")

def _macos_run_impl(ctx):
    archive = ctx.attr.app[AppleBundleInfo].archive
    launcher = ctx.actions.declare_file(ctx.label.name + ".sh")
    ctx.actions.expand_template(
        template = ctx.file._template,
        output = launcher,
        substitutions = {"%bundle_name%": ctx.attr.app[AppleBundleInfo].bundle_name},
        is_executable = True,
    )
    return [DefaultInfo(
        executable = launcher,
        files = depset([archive]),
        runfiles = ctx.runfiles(root_symlinks = {"macos_app_archive": archive}),
    )]

macos_run = rule(
    implementation = _macos_run_impl,
    executable = True,
    attrs = {
        "app": attr.label(mandatory = True, providers = [AppleBundleInfo]),
        "_template": attr.label(default = ":run.sh", allow_single_file = True),
    },
)
