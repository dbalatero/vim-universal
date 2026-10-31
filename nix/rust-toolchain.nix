# Shared Rust toolchain for devenv and Bazel
# Uses the nixpkgs-src and rust-overlay revisions pinned in devenv.lock.
{
  system ? builtins.currentSystem,
}:
let
  lock = builtins.fromJSON (builtins.readFile ../devenv.lock);
  fetchLockedGitHub =
    name:
    let
      source = lock.nodes.${name}.locked;
    in
    builtins.fetchTarball {
      url = "https://github.com/${source.owner}/${source.repo}/archive/${source.rev}.tar.gz";
      sha256 = source.narHash;
    };

  pkgs = import (fetchLockedGitHub "nixpkgs-src") {
    inherit system;
    config = { };
    overlays = [
      (import (fetchLockedGitHub "rust-overlay"))
    ];
  };

in
pkgs.rust-bin.stable."1.99.1".default.override {
  extensions = [
    "rust-analyzer"
    "rust-src"
  ];
}
