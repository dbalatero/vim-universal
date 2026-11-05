{ pkgs }:
pkgs.stdenvNoCC.mkDerivation {
  pname = "sourcekit-bazel-bsp";
  version = "0.8.3";
  src = pkgs.fetchurl {
    url = "https://github.com/spotify/sourcekit-bazel-bsp/releases/download/0.8.3/sourcekit-bazel-bsp-0.8.3-darwin.zip";
    sha256 = "c9329c4a95126f60fbdc576561ae66b4bc9354b3e2f059e128d1e3a386529bfc";
  };
  nativeBuildInputs = [ pkgs.unzip ];
  sourceRoot = ".";
  installPhase = ''
    mkdir -p "$out/bin"
    cp sourcekit-bazel-bsp "$out/bin/"
    chmod +x "$out/bin/sourcekit-bazel-bsp"
  '';
  # Preserve the release signature. SourceKit-LSP itself still comes from Xcode.
  dontFixup = true;
}
