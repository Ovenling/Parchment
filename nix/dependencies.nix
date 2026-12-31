{ pkgs }:
{
  nativeBuildInputs = [ pkgs.pkg-config ];
  runtimeTools = with pkgs; [ xdg-utils poppler-utils ffmpeg-headless libnotify libsecret pulseaudio bashInteractive ];
  runtimeLibraries = with pkgs; [
    sqlcipher
    libfido2
    fontconfig
    cairo
    pango
    libglvnd
    libx11
    libxcb
    libxcursor
    libxi
    libxkbcommon
    libxrandr
    libxrender
    wayland
  ];
}
