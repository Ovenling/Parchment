{
  description = "Parchment, a native local notebook for Linux";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/ec2d622de0773551768cf98f3fc50cbcc003b9c5";
    crane.url = "github:ipetkov/crane";
  };

  outputs =
    {
      self,
      nixpkgs,
      crane,
    }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };
      inherit (pkgs) lib;
      craneLib = crane.mkLib pkgs;
      dependencies = import ./nix/dependencies.nix { inherit pkgs; };
      manifest = builtins.fromTOML (builtins.readFile ./Cargo.toml);
      appId = "ing.ovenl.parchment";

      commonArgs = {
        cargoVendorDir = craneLib.vendorCargoDeps {
          cargoLock = ./Cargo.lock;
          outputHashes = {
            "git+https://github.com/Ovenling/ovenling-hotkeys?rev=b6ff4d7caf80a61c8f5fcc870fb89a9bf6d83372#b6ff4d7caf80a61c8f5fcc870fb89a9bf6d83372" = "sha256-XqGus5LK+OjI97H4B7xz0lR85F2cM6CTsrgd9oJ6+MA=";
            "git+https://github.com/Ovenling/ovenling-ui?rev=2306c9b9c40fcc01250957ca27e998cb21bf7473#2306c9b9c40fcc01250957ca27e998cb21bf7473" = "sha256-7pMTu7QgDqytSXZW42qZS3yO9aRPcrQ9jozoZPfFd7k=";
          };
        };
        pname = manifest.package.name;
        inherit (manifest.workspace.package) version;
        src = lib.fileset.toSource {
          root = ./.;
          fileset = lib.fileset.unions [
            ./Cargo.toml
            ./Cargo.lock
            ./build.rs
            ./assets
            ./packaging/desktop
            ./src
            ./parchment-core
            ./parchment-sync
            ./LICENSE
            ./parchmentd
            ./vendor/smithay-clipboard
          ];
        };
        cargoExtraArgs = "--locked --offline --workspace";
        doCheck = true;
        strictDeps = true;
        env.PARCHMENT_SECRET_TOOL = "${pkgs.libsecret}/bin/secret-tool";
        nativeBuildInputs = dependencies.nativeBuildInputs ++ [
          pkgs.desktop-file-utils
          pkgs.makeWrapper
        ];
        buildInputs = dependencies.runtimeLibraries;
      };

      cargoArtifacts = craneLib.buildDepsOnly (
        commonArgs
        // {
          # The registry egui-winit crate needs the real API of our local clipboard patch.
          extraDummyScript = ''
            cp -r --remove-destination ${./vendor/smithay-clipboard/src}/. "$out/vendor/smithay-clipboard/src/"
          '';
        }
      );

      parchment = craneLib.buildPackage (
        commonArgs
        // {
          inherit cargoArtifacts;
          OVENLING_REVISION = self.shortRev or self.dirtyShortRev or "Local build";
          nativeCheckInputs = [ pkgs.poppler-utils pkgs.ffmpeg-headless ];
          preCheck = ''
            export XDG_CACHE_HOME="$TMPDIR/cache"
            mkdir -p "$XDG_CACHE_HOME"
            export FONTCONFIG_FILE=${pkgs.makeFontsConf { fontDirectories = [ pkgs.dejavu_fonts ]; }}
          '';

          postInstall = ''
            desktop-file-validate packaging/desktop/ing.ovenl.parchment.desktop
            install -Dm644 packaging/desktop/ing.ovenl.parchment.desktop "$out/share/applications/${appId}.desktop"
            install -Dm644 assets/parchment.svg "$out/share/icons/hicolor/scalable/apps/${appId}.svg"
            for icon in assets/icons/*/${appId}.png; do
              size="$(basename "$(dirname "$icon")")"
              install -Dm644 "$icon" "$out/share/icons/hicolor/$size/apps/${appId}.png"
            done
            install -Dm644 ${./LICENSE} "$out/share/licenses/parchment/LICENSE"
            install -Dm644 -t "$out/share/licenses/parchment" assets/fonts/*.txt assets/licenses/*.txt assets/licenses/linux/*.txt
            install -Dm644 assets/licenses/rust/notices.json.gz "$out/share/licenses/parchment/rust-notices.json.gz"
            install -Dm644 assets/lucide/LICENSE "$out/share/licenses/parchment/Lucide.txt"
            install -Dm644 vendor/smithay-clipboard/LICENSE "$out/share/licenses/parchment/smithay-clipboard.txt"
            install -Dm644 -t "$out/share/licenses/parchment/icon-catalog" assets/icon-catalog/*.txt
            install -Dm644 assets/syntax/ACKNOWLEDGEMENTS.txt "$out/share/licenses/parchment/Syntax.txt"
            wrapProgram "$out/bin/parchmentd" \
              --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath [ pkgs.wayland ]}
            wrapProgram "$out/bin/parchment" \
              --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath dependencies.runtimeLibraries} \
              --suffix PATH : ${lib.makeBinPath dependencies.runtimeTools}
          '';

          doInstallCheck = true;
          installCheckPhase = ''
            runHook preInstallCheck
            for notice in assets/licenses/linux/*.txt; do
              cmp "$notice" "$out/share/licenses/parchment/$(basename "$notice")"
            done
            "$out/bin/parchment" --help
            "$out/bin/parchmentd" --help
            XDG_STATE_HOME="$TMPDIR/shortcut-state" "$out/bin/parchmentd" --shortcuts
            # Inspect the ELF, not the launcher that supplies optional Wayland libraries.
            daemonLibs="$(${pkgs.binutils}/bin/readelf -d "$out/bin/.parchmentd-wrapped")"
            if grep -E 'NEEDED.*lib(cairo|pango|fido2|X11|wayland|gtk|glib|gio|gobject|GL\.)' <<< "$daemonLibs"; then
              echo "parchmentd must stay free of desktop libraries" >&2
              exit 1
            fi
            runHook postInstallCheck
          '';

          meta = {
            description = manifest.package.description;
            mainProgram = "parchment";
            license = lib.licenses.mit;
            platforms = [ system ];
          };
        }
      );
    in
    {
      packages.${system} = {
        default = parchment;
        inherit parchment;
      };
      apps.${system} = rec {
        default = parchment;
        parchment = {
          type = "app";
          program = lib.getExe self.packages.${system}.parchment;
          meta.description = manifest.package.description;
        };
      };
      homeManagerModules.parchment = self.homeManagerModules.default;
      homeManagerModules.default = import ./nix/sync-module.nix {
        package = parchment;
        homeManager = true;
      };
      nixosModules.parchment = self.nixosModules.default;
      nixosModules.default = import ./nix/sync-module.nix {
        package = parchment;
        homeManager = false;
      };
      checks.${system} = {
        inherit parchment;
        modules = import ./nix/module-check.nix {
          inherit
            self
            nixpkgs
            pkgs
            system
            ;
        };
      };
    };
}
