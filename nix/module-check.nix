{
  self,
  nixpkgs,
  pkgs,
  system,
}:
let
  inherit (pkgs) lib;
  package = self.packages.${system}.default;
  app = self.apps.${system}.default;
  # ExecStart must follow the binary output even if the default output differs.
  split =
    pkgs.runCommand "parchment-split"
      {
        outputs = [
          "out"
          "bin"
        ];
      }
      ''
        mkdir -p "$out" "$bin/bin"
        ln -s ${pkgs.coreutils}/bin/true "$bin/bin/parchmentd"
      '';
  override = {
    enable = true;
    package = split;
  };

  nixos =
    module: settings:
    (nixpkgs.lib.nixosSystem {
      inherit system;
      modules = [
        module
        {
          system.stateVersion = "26.05";
          services.parchment = settings;
        }
      ];
    }).config;
  disabled = nixos self.nixosModules.default { };
  enabled = nixos self.nixosModules.default { enable = true; };
  firewallOnly = nixos self.nixosModules.default { openFirewall = true; };
  hasPort =
    config: protocol: builtins.elem 35981 config.networking.firewall."allowed${protocol}Ports";
  scoped = nixos self.nixosModules.parchment (
    override
    // {
      openFirewall = true;
      users = [
        "alice"
        "bob"
        "alice"
      ];
    }
  );
  badUser = nixos self.nixosModules.default {
    enable = true;
    users = [ "|@system" ];
  };
  userUnit = config: config.systemd.user.services.parchmentd;
  text = scoped.systemd.user.units."parchmentd.service".text;
  lines = lib.splitString "\n" text;
  conditions = builtins.filter (lib.hasPrefix "ConditionUser=") lines;

  # Check the Home Manager interface without adding another flake input.
  home =
    module: settings:
    (lib.evalModules {
      specialArgs = { inherit pkgs; };
      modules = [
        module
        {
          options.home.packages = lib.mkOption {
            type = lib.types.listOf lib.types.package;
            default = [ ];
          };
          options.xdg.configFile = lib.mkOption {
            type = lib.types.attrs;
            default = { };
          };
          options.systemd.user.services = lib.mkOption {
            type = lib.types.attrs;
            default = { };
          };
          config.services.parchment = settings;
        }
      ];
    }).config;
  homeOff = home self.homeManagerModules.default { };
  homeOn = home self.homeManagerModules.parchment override;
  integrated =
    users:
    nixos {
      imports = [ self.nixosModules.default ];
      options.home-manager.users = lib.mkOption {
        type = lib.types.attrsOf lib.types.raw;
        default = users;
      };
    } { };
  homeClosed = integrated {
    alice = homeOn;
    bob = home self.homeManagerModules.default { openFirewall = true; };
  };
  homeOpen = integrated {
    alice = { };
    bob = home self.homeManagerModules.default {
      enable = true;
      openFirewall = true;
    };
  };
  homePath = home self.homeManagerModules.default {
    enable = true;
    package = "${package}";
  };
  keys = override // {
    settings.globalShortcuts.quickCapture = [ "Ctrl+Alt+J" ];
  };
  homeKeys = home self.homeManagerModules.default keys;
  systemKeys = nixos self.nixosModules.default keys;
  unbound = home self.homeManagerModules.default (
    override
    // {
      settings.globalShortcuts.quickCapture = [ ];
    }
  );
  shortcutFile = config: config.xdg.configFile."ing.ovenl.parchment/config.nix.toml".source;
  homeUnit = userUnit homeOn;
  checkService =
    service:
    service.ExecStart == "${split.bin}/bin/parchmentd"
    && service.UMask == "0077"
    && service.LimitCORE == 0
    && service.NoNewPrivileges
    && service.Restart == "on-failure";
in
assert !(disabled.systemd.user.services ? parchmentd);
assert !(firewallOnly.systemd.user.services ? parchmentd);
assert !(builtins.elem package firewallOnly.environment.systemPackages);
assert !enabled.services.parchment.openFirewall;
assert !homeOn.services.parchment.openFirewall;
assert !(homeOpen.systemd.user.services ? parchmentd);
assert !(homeOpen.systemd.user.services ? parchment-shortcuts);
assert !(builtins.elem package homeOpen.environment.systemPackages);
assert builtins.all
  (
    protocol:
    !(hasPort disabled protocol)
    && !(hasPort enabled protocol)
    && !(hasPort homeClosed protocol)
    && hasPort homeOpen protocol
    && hasPort firewallOnly protocol
    && hasPort scoped protocol
  )
  [
    "UDP"
    "TCP"
  ];
assert !(disabled.systemd.user.services ? parchment-shortcuts);
assert !(homeOn.xdg.configFile ? "ing.ovenl.parchment/config.nix.toml");
assert
  homeKeys.systemd.user.services.parchment-shortcuts.Install.WantedBy
  == [ "graphical-session.target" ];
assert
  scoped.systemd.user.services.parchment-shortcuts.unitConfig.ConditionUser == (userUnit scoped)
  .unitConfig.ConditionUser;
assert !(builtins.elem package disabled.environment.systemPackages);
assert !(homeOff.systemd.user.services ? parchmentd) && homeOff.home.packages == [ ];
assert builtins.elem package enabled.environment.systemPackages;
assert (userUnit enabled).unitConfig.ConditionUser == [ "!@system" ];
assert (userUnit enabled).serviceConfig.ExecStart == "${package}/bin/parchmentd";
assert !(scoped.systemd.services ? parchmentd);
assert builtins.elem split scoped.environment.systemPackages;
assert checkService (userUnit scoped).serviceConfig;
assert checkService homeUnit.Service;
assert (userUnit homePath).Service.ExecStart == "${package}/bin/parchmentd";
assert homeOn.home.packages == [ split ];
assert
  homeKeys.xdg.configFile."ing.ovenl.parchment/config.nix.toml".source
  == systemKeys.environment.etc."xdg/ing.ovenl.parchment/config.nix.toml".source;
assert
  homeKeys.systemd.user.services.parchment-shortcuts.Service.ExecStart
  == "${split.bin}/bin/parchmentd --shortcuts";
assert (userUnit systemKeys).serviceConfig.ExecStart == "${split.bin}/bin/parchmentd";
assert homeUnit.Install.WantedBy == [ "default.target" ];
assert (userUnit scoped).wantedBy == [ "default.target" ];
assert
  conditions == [
    "ConditionUser=!@system"
    "ConditionUser=|alice"
    "ConditionUser=|bob"
  ];
assert !(builtins.tryEval (builtins.deepSeq badUser.services.parchment.users true)).success;
assert builtins.elem "ExecStart=${split.bin}/bin/parchmentd" lines;
assert self.packages.${system}.parchment == package;
assert app.type == "app" && app.program == "${package}/bin/parchment";
assert self.apps.${system}.parchment == app;
pkgs.runCommand "parchment-module-check" { nativeBuildInputs = [ pkgs.python3 ]; } ''
  probe=${homeKeys.systemd.user.services.parchment-shortcuts.Service.ExecCondition}
  unset DISPLAY WAYLAND_DISPLAY
  if "$probe"; then echo "headless shortcut service" >&2; exit 1; fi
  DISPLAY=:1 "$probe"
  WAYLAND_DISPLAY=wayland-1 "$probe"
  python3 - ${shortcutFile homeKeys} ${shortcutFile unbound} <<'PY'
  import sys
  import tomllib
  from pathlib import Path

  bound, unbound = [tomllib.loads(Path(p).read_text()) for p in sys.argv[1:]]
  assert bound == {"global_shortcuts": {"quick_capture": ["Ctrl+Alt+J"]}}
  assert unbound == {"global_shortcuts": {"quick_capture": []}}
  PY
  touch "$out"
''
