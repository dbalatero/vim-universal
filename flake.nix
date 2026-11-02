{
  # This flake just bootstraps `devenv`.
  description = "vim-universal devenv bootstrap";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs =
    { nixpkgs, ... }:
    let
      supportedSystems = [
        "aarch64-darwin"
        "x86_64-darwin"
      ];

      forAllSystems =
        function:
        nixpkgs.lib.genAttrs supportedSystems (
          system:
          function (
            import nixpkgs {
              inherit system;
            }
          )
        );
    in
    {
      devShells = forAllSystems (pkgs: {
        default =
          (pkgs.mkShell.override {
            # Bootstrap devenv without injecting a compiler or the Apple SDK,
            # so we can provide our own system SDK
            stdenv = pkgs.stdenvNoCC.override {
              # stdenvNoCC == no compilers
              # remove the SDK
              extraBuildInputs = [ ];
            };
          })
            {
              packages = [ pkgs.devenv ];
            };
      });
    };
}
