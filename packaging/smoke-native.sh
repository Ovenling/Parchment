#!/usr/bin/env bash
# Exercise an installed package in a disposable profile with no desktop session.
set -euo pipefail
version=${1:?missing release version}
(( EUID != 0 )) || { echo "Run this check as an unprivileged user" >&2; exit 1; }
umask 077
keep_profile=${2:-}
if [[ -z $keep_profile ]]; then
    root=$(mktemp -d)
else
    root=$keep_profile
    mkdir -- "$root"
fi
editor='' server='' daemon=''
stop_child() {
    kill "$1" 2>/dev/null || true
    wait "$1" 2>/dev/null || true
}
# shellcheck disable=SC2329 # Invoked by the EXIT trap.
cleanup() {
    if [[ -n ${editor:-} ]]; then stop_child "$editor"; fi
    if [[ -n ${daemon:-} ]]; then stop_child "$daemon"; fi
    if [[ -n ${server:-} ]]; then stop_child "$server"; fi
    if [[ -z $keep_profile ]]; then rm -rf -- "$root"; fi
}
trap cleanup EXIT
export TMPDIR="$root" HOME="$root" XDG_CONFIG_HOME="$root/config" XDG_CACHE_HOME="$root/cache"
export XDG_DATA_HOME="$root/data" XDG_STATE_HOME="$root/state" XDG_RUNTIME_DIR="$root/run"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$root/no-bus" LIBGL_ALWAYS_SOFTWARE=1
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET LD_LIBRARY_PATH
mkdir "$XDG_RUNTIME_DIR"
cd "$HOME"

id=ing.ovenl.parchment
desktop=/usr/share/applications/$id.desktop
desktop-file-validate "$desktop"
grep -Fxq 'Exec=parchment' "$desktop"
grep -Fxq 'Exec=parchment --capture' "$desktop"
test -s "/usr/share/icons/hicolor/512x512/apps/$id.png"
test -s /usr/share/doc/parchment/copyright
test -s /usr/share/doc/parchment/README.md
for notice in GLib Pango Cairo glibc glibc-LICENSES LGPL-2.1 SQLCipher; do
    test -s "/usr/share/doc/parchment/licenses/$notice.txt"
done
test -s /usr/share/doc/parchment/licenses/rust-notices.json.gz
grep -Fxq 'ExecStart=/usr/bin/parchmentd' /usr/lib/systemd/user/parchmentd.service
for link in /{etc,usr/lib}/systemd/user/*.{wants,requires}/parchmentd.service; do
    [[ ! -e $link && ! -L $link ]] || { echo "Unexpected daemon activation: $link" >&2; exit 1; }
done
/usr/bin/parchment --help | grep -F 'Usage: parchment '
/usr/bin/parchmentd --help | grep -F 'Usage: parchmentd'
for tool in pdfinfo pdftoppm pdftotext; do "$tool" -v; done
secret-tool --help > keyring.log 2>&1 || [[ $? == 2 ]]
grep -F 'secret-tool lookup' keyring.log
notify-send --version
paplay --version
xdg-open --version

# No registered workspaces, systemd or display. Only one idle daemon may run.
/usr/bin/parchmentd > daemon.log 2>&1 &
daemon=$!
guard="$XDG_STATE_HOME/ing.ovenl.parchment/sync/daemon.lock"
for _ in {1..100}; do
    if [[ -f $guard ]] && ! flock -n "$guard" true; then break; fi
    kill -0 "$daemon" 2>/dev/null || break
    sleep .1
done

# Wait through one idle polling interval so a startup error fails this check.
sleep 2
if [[ ! -f $guard ]] || ! kill -0 "$daemon" 2>/dev/null || flock -n "$guard" true; then
    cat daemon.log >&2
    echo "Parchment daemon failed to hold its lock" >&2
    exit 1
fi
stop_child "$daemon"
unset daemon
flock -n "$guard" true

Xvfb -displayfd 3 -nolisten tcp -screen 0 1280x800x24 3>display >xvfb.log 2>&1 &
server=$!
for _ in {1..100}; do
    [[ ! -s display ]] || break
    kill -0 "$server" 2>/dev/null || break
    sleep .1
done
[[ $(<display) =~ ^[0-9]+$ ]] || { cat xvfb.log >&2; exit 1; }
DISPLAY=:$(<display)
export DISPLAY XDG_SESSION_TYPE=x11
# The shortcut helper must be able to acquire an X11 key grab even when
# Wayland is not installed. The desktop editor will reuse this owner.
mkdir -p "$XDG_CONFIG_HOME/$id"
printf '%s\n' '[global_shortcuts]' 'quick_capture = ["Ctrl+Alt+J"]' > "$XDG_CONFIG_HOME/$id/config.toml"
/usr/bin/parchmentd --shortcuts > shortcuts.log 2>&1 &
daemon=$!
owner="$XDG_STATE_HOME/$id/sync/quick-capture.lock"
for _ in {1..100}; do
    [[ ! -e $owner ]] || break
    kill -0 "$daemon" 2>/dev/null || break
    sleep .1
done
/usr/bin/parchment > editor.log 2>&1 &
editor=$!
workspace="$XDG_DATA_HOME/ing.ovenl.parchment/workspace.sqlite3"
for _ in {1..300}; do
    kill -0 "$editor" 2>/dev/null || break
    if [[ -s $workspace && -d $XDG_STATE_HOME/ing.ovenl.parchment/workspaces ]] && xwininfo -root -tree 2>/dev/null | grep -i parchment; then
        if ! kill -0 "$daemon" || [[ ! -f $owner || -f ${owner%.*}-error.json ]] || flock -n "$owner" true; then
            cat shortcuts.log >&2
            echo "X11 Quick capture listener did not acquire its shortcut" >&2
            exit 1
        fi
        printf 'Parchment %s passed the native editor and daemon checks.\n' "$version"
        exit 0
    fi
    sleep .1
done
cat editor.log xvfb.log >&2
echo "Parchment did not open a window and create a workspace" >&2
exit 1
