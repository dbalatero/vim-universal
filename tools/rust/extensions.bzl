"""Import the shared Nix Rust toolchain into Bazel."""

load("@rules_nixpkgs_core//:nixpkgs.bzl", "nixpkgs_package")

def _nix_rust_impl(_module_ctx):
    nixpkgs_package(
        name = "nix_rust",
        nix_file = "//nix:rust-toolchain.nix",
        nix_file_deps = ["//:devenv.lock"],
        build_file = "//tools/rust:toolchain.BUILD.bazel",
        repositories = {
            "project-rust": "//nix:rust-toolchain.nix",
        },
    )

nix_rust = module_extension(
    implementation = _nix_rust_impl,
)
