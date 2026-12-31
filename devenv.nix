{ pkgs, ... }:
let
  dependencies = import ./nix/dependencies.nix { inherit pkgs; };
in
{
  packages =
    dependencies.nativeBuildInputs
    ++ dependencies.runtimeLibraries
    ++ dependencies.runtimeTools
    ++ (with pkgs; [
      cargo
      clippy
      desktop-file-utils
      python3
      rustc
      rustfmt
      stdenv.cc
    ]);

  env.LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath dependencies.runtimeLibraries;
  env.PARCHMENT_SECRET_TOOL = "${pkgs.libsecret}/bin/secret-tool";

  # Keep the Android toolchain optional for desktop-only contributors.
  profiles.android.module = {
    packages = [ pkgs.gnumake pkgs.perl pkgs.jdk17_headless ];
    env.JAVA_HOME = "${pkgs.jdk17_headless}";
    scripts.android-apk.exec = ''
      set -euo pipefail
      toolchain=$(${pkgs.rustup}/bin/rustup which --toolchain stable rustc)
      export PATH="$(dirname "$toolchain"):$PATH"
      exec ./android/build.sh "$@"
    '';
  };

  # Keep MinGW out of the native build's compiler search path.
  profiles.windows.module = {
    packages = with pkgs; [ gnumake perl nsis ];
    scripts.windows-installer.exec = ''
      set -euo pipefail
      toolchain=$(${pkgs.rustup}/bin/rustup which --toolchain stable rustc)
      export PATH="$(dirname "$toolchain"):${pkgs.pkgsCross.mingwW64.stdenv.cc}/bin:$PATH"
      export NIX_LDFLAGS_x86_64_w64_mingw32="-L${pkgs.pkgsCross.mingwW64.windows.pthreads}/lib"
      exec ./packaging/windows/build.sh
    '';
  };

  scripts.dev-check.exec = ''
    set -euo pipefail
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo test --workspace --locked
    python3 tools/collect-rust-licenses.py --check
    desktop-file-validate packaging/desktop/ing.ovenl.parchment.desktop
  '';
}
