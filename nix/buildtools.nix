# Buildifier from the same Nixpkgs revision as the development environment.
{ system ? builtins.currentSystem }:
let
  lock = builtins.fromJSON (builtins.readFile ../devenv.lock);
  source = lock.nodes.nixpkgs-src.locked;
  pkgs = import (builtins.fetchTarball {
    url = "https://github.com/${source.owner}/${source.repo}/archive/${source.rev}.tar.gz";
    sha256 = source.narHash;
  }) { inherit system; config = {}; };
in pkgs.bazel-buildtools
