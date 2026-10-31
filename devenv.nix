{ pkgs, ... }:
let
  appleTool =
    name:
    pkgs.writeShellScriptBin name ''
      # Ignore Nix's developer directory; preserve explicit Apple selections.
      case "''${DEVELOPER_DIR:-}" in
        /nix/store/*) unset DEVELOPER_DIR ;;
      esac
      unset SDKROOT

      # Resolve without our wrappers on PATH to prevent recursion.
      tool=$(PATH=/usr/bin:/bin /usr/bin/xcrun --find "${name}") || exit 1
      exec "$tool" "$@"
    '';
in
{
  env = {
    DEVELOPER_DIR = "/Applications/Xcode.app/Contents/Developer";
  };

  languages = {
    rust = {
      enable = true;
      channel = "stable";

      # Use the package shared in here to configure the Rust toolchain
      toolchainPackage = import ./nix/rust-toolchain.nix {
        system = pkgs.stdenv.hostPlatform.system;
      };
    };

    swift = {
      # Disable it so we can manage it below
      enable = false;
    };
  };

  packages =
    with pkgs;
    [
      bazel
      bazel-buildtools
    ]
    ++ map appleTool [
      "swift"
      "swiftc"
      "sourcekit-lsp"
      "swift-format"
    ];
}
