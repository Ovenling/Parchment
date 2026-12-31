{ package, homeManager }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.parchment;
  port = 35981;
  homeFirewallRequested = lib.any (
    user: (user.services.parchment.enable or false) && (user.services.parchment.openFirewall or false)
  ) (builtins.attrValues (config.home-manager.users or { }));
  description = "Parchment background LAN synchronization";
  quickCapture = cfg.settings.globalShortcuts.quickCapture;
  settingsFile = (pkgs.formats.toml { }).generate "parchment-config.nix.toml" {
    global_shortcuts.quick_capture = quickCapture;
  };
  users = [ "!@system" ] ++ map (name: "|${name}") (lib.unique cfg.users);
  shortcutService = service // {
    # Keep this check out of the unit's OR group of allowed users.
    ExecCondition = toString (
      pkgs.writeShellScript "parchment-graphical-session" ''
        [ -n "$WAYLAND_DISPLAY" ] || [ -n "$DISPLAY" ]
      ''
    );
    ExecStart = "${lib.getBin cfg.package}/bin/parchmentd --shortcuts";
    Restart = "on-abnormal";
  };
  shortcutDescription = "Parchment Quick capture shortcuts";
  graphical = [ "graphical-session.target" ];
  wantedBy = [ "default.target" ];
  service = {
    Type = "simple";
    # Resolve split packages while accepting an explicitly chosen store path.
    ExecStart = "${lib.getBin cfg.package}/bin/parchmentd";
    Restart = "on-failure";
    RestartSec = 5;
    UMask = "0077";
    LimitCORE = 0;
    NoNewPrivileges = true;
  };
in
{
  options.services.parchment = {
    enable = lib.mkEnableOption "Parchment and its per-user LAN sync daemon for opted-in workspaces";
    settings.globalShortcuts.quickCapture = lib.mkOption {
      type = lib.types.nullOr (lib.types.listOf lib.types.str);
      default = null;
      example = [ "Ctrl+Alt+J" ];
      description = "Keys for Quick capture on X11 or Wayland compositors with xx-hotkey-v1. Empty disables inherited shortcuts.";
    };
    package = lib.mkOption {
      type = lib.types.package;
      default = package;
      defaultText = lib.literalExpression "parchment.packages.x86_64-linux.default";
      description = "Parchment package used by both the desktop application and the sync daemon.";
    };
    openFirewall = lib.mkEnableOption ''
      UDP discovery and TCP pairing and synchronization on port ${toString port} on all interfaces.
      The NixOS module honors this option directly or for any integrated Home Manager
      user with Parchment enabled. Standalone Home Manager cannot change the firewall
    '';
  }
  // lib.optionalAttrs (!homeManager) {
    users = lib.mkOption {
      type = lib.types.listOf (lib.types.strMatching "[a-zA-Z_][a-zA-Z0-9_.-]*");
      default = [ ];
      example = [ "alice" ];
      description = ''
        Start the sync daemon only for these login names. An empty list
        enables the user unit for all non-system accounts. Each user opts
        individual workspaces into background sync in Parchment.
      '';
    };
  };

  config =
    if homeManager then
      lib.mkIf cfg.enable {
        home.packages = [ cfg.package ];
        xdg.configFile = lib.mkIf (quickCapture != null) {
          "ing.ovenl.parchment/config.nix.toml".source = settingsFile;
        };
        systemd.user.services.parchment-shortcuts = {
          Unit = {
            Description = shortcutDescription;
            PartOf = graphical;
          };
          Service = shortcutService;
          Install.WantedBy = graphical;
        };
        systemd.user.services.parchmentd = {
          Unit.Description = description;
          Service = service;
          Install.WantedBy = wantedBy;
        };
      }
    else
      lib.mkMerge [
        (lib.mkIf (cfg.openFirewall || homeFirewallRequested) {
          networking.firewall.allowedUDPPorts = [ port ];
          networking.firewall.allowedTCPPorts = [ port ];
        })
        (lib.mkIf cfg.enable {
          environment.systemPackages = [ cfg.package ];
          environment.etc = lib.mkIf (quickCapture != null) {
            "xdg/ing.ovenl.parchment/config.nix.toml".source = settingsFile;
          };
          systemd.user.services.parchment-shortcuts = {
            description = shortcutDescription;
            partOf = graphical;
            wantedBy = graphical;
            unitConfig.ConditionUser = users;
            serviceConfig = shortcutService;
          };
          systemd.user.services.parchmentd = {
            inherit description wantedBy;
            # Require a regular account and, when specified, one of the named users.
            unitConfig.ConditionUser = users;
            serviceConfig = service;
          };
        })
      ];
}
