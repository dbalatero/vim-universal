"""Import the environment's pinned Buildifier and selected Apple swift-format."""

load("@rules_nixpkgs_core//:nixpkgs.bzl", "nixpkgs_package")

def _apple_format_impl(ctx):
    # Match devenv's Apple wrappers: ignore Nix's developer directory and SDK.
    developer = ctx.os.environ.get("DEVELOPER_DIR", "")
    env = {"SDKROOT": ""}
    if developer.startswith("/nix/store/"):
        env["DEVELOPER_DIR"] = ""
    result = ctx.execute(["/usr/bin/xcrun", "--find", "swift-format"], environment = env)
    if result.return_code:
        fail(result.stderr)
    tool = result.stdout.strip()
    ctx.watch(tool)

    # xcode-select can change without the selected binary itself changing.
    ctx.watch("/var/db/xcode_select_link")
    version = ctx.execute([tool, "--version"])
    if version.return_code:
        fail(version.stderr)
    ctx.symlink(tool, "swift-format")
    ctx.file("identity.txt", tool + "\n" + version.stdout)
    ctx.file("BUILD.bazel", 'exports_files(["swift-format", "identity.txt"], visibility = ["//visibility:public"])\n')

_apple_format = repository_rule(
    implementation = _apple_format_impl,
    local = True,
    configure = True,
    environ = ["DEVELOPER_DIR"],
)

def _style_tools_impl(_ctx):
    nixpkgs_package(
        name = "nix_buildtools",
        nix_file = "//nix:buildtools.nix",
        nix_file_deps = ["//:devenv.lock"],
        build_file_content = 'exports_files(["bin/buildifier"], visibility = ["//visibility:public"])',
        repositories = {"project-buildtools": "//nix:buildtools.nix"},
    )
    _apple_format(name = "apple_format")

style_tools = module_extension(implementation = _style_tools_impl)
