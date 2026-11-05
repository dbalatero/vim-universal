{ pkgs, ... }:
let
  # Expose the host's Xcode selector to the dev shell.
  # Xcode itself remains provided by the host, not pinned by Nix.
  xcodeSelect = pkgs.writeShellScriptBin "xcode-select" ''
    exec /usr/bin/xcode-select "$@"
  '';

  # Bazel actions have a separate PATH from the dev shell. Prefer Nix tools,
  # with system directories as a fallback for Apple's macOS build utilities.
  bazelActionPath = pkgs.lib.makeBinPath (
    with pkgs;
    [
      bash
      coreutils
      diffutils
      file
      findutils
      gawk
      gnugrep
      gnupatch
      gnused
      gnutar
      gzip
      python3
      unzip
      which
      zip

      xcodeSelect
    ]
  );
  bazelAppleConfig = pkgs.writeText "bazel-apple-tools.bazelrc" ''
    build --action_env=PATH=${bazelActionPath}:/usr/bin:/bin:/usr/sbin:/sbin
    build --host_action_env=PATH=${bazelActionPath}:/usr/bin:/bin:/usr/sbin:/sbin
  '';
  bazelWithAppleTools = pkgs.writeShellScriptBin "bazel" ''
    exec ${pkgs.bazel_9}/bin/bazel --bazelrc=${bazelAppleConfig} "$@"
  '';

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
  # Use the system provided XCode/SDK, not the Nix-flavored one that is behind
  # cutting-edge.
  apple.sdk = null;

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
      bazelWithAppleTools
      bazel-buildtools
      just
      xcodeSelect
    ]
    ++ map appleTool [
      "swift"
      "swiftc"
      "sourcekit-lsp"
      "swift-format"
    ];
}
