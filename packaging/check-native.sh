#!/usr/bin/env bash
# Run in a fresh target image, separate from the build environment.
set -euo pipefail
source packaging/native-target.sh
package="$output/$filename"
test -s "$package"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

if [[ $format == deb ]]; then
    apt-get -o Acquire::Retries=3 update
    # Minimal Ubuntu images exclude /usr/share/doc by default. Include the
    # package documentation here so we can check it before and after purge.
    apt-get install -y --no-install-recommends \
        -o 'Dpkg::Options::=--path-include=/usr/share/doc/parchment/*' "$package"
    [[ $(dpkg-query -W -f='${Status} ${Version} ${Architecture}' "$name") == "install ok installed $version-$revision amd64" ]]
    dpkg-query -L "$name" > "$work/paths"
else
    # The Fedora container may omit documentation by default.
    dnf install -y --setopt=tsflags= --setopt=install_weak_deps=False "$package"
    [[ $(rpm -q --qf '%{VERSION}-%{RELEASE} %{ARCH}' "$name") == "$version-$revision x86_64" ]]
    rpm -ql "$name" > "$work/paths"
fi

# Check dependencies before the headless display tools can mask missing ones.
for binary in /usr/bin/parchment /usr/bin/parchmentd; do
    test -x "$binary"
    links=$(ldd "$binary")
    if [[ $links == *'not found'* || $links == *'/nix/store/'* ||
          $links == *'libsqlcipher.so'* || $links == *'libsqlite3.so'* ]]; then
        printf 'Unexpected dependencies for %s\n%s\n' "$binary" "$links" >&2
        exit 1
    fi
done
# The window backend loads these by name, outside the ELF dependency list.
libraries=$(ldconfig -p)
for lib in libwayland-client.so.0 libwayland-egl.so.1 libwayland-cursor.so.0 \
           libxkbcommon.so.0 libxkbcommon-x11.so.0 libX11.so.6 libX11-xcb.so.1 \
           libXcursor.so.1 libXi.so.6 libXrandr.so.2 libXrender.so.1 libxcb.so.1 \
           libGL.so.1 libEGL.so.1; do
    [[ $libraries == *"$lib "* ]] || { echo "Missing runtime library: $lib" >&2; exit 1; }
done
for tool in pdfinfo pdftoppm pdftotext secret-tool notify-send paplay xdg-open; do
    command -v "$tool" >/dev/null || { echo "Missing runtime helper: $tool" >&2; exit 1; }
done
files=()
while IFS= read -r path; do
    if [[ -f $path || -L $path ]]; then files+=("$path"); fi
done < "$work/paths"
(( ${#files[@]} > 0 ))

if [[ $format == deb ]]; then
    apt-get install -y --no-install-recommends desktop-file-utils util-linux \
        xvfb x11-utils xkb-data fonts-dejavu-core libgl1-mesa-dri libglx-mesa0 libegl-mesa0
else
    dnf install -y --setopt=install_weak_deps=False desktop-file-utils util-linux \
        xorg-x11-server-Xvfb xwininfo xkeyboard-config dejavu-sans-fonts \
        mesa-dri-drivers mesa-libEGL mesa-libGL libglvnd-glx
fi

# Avoid PAM, user services and the builder's environment.
chmod 711 "$work"
install -m644 packaging/smoke-native.sh "$work/smoke-native.sh"
mkdir -m 700 "$work/user"
chown nobody "$work/user"
setpriv --reuid=nobody --regid="$(id -g nobody)" --clear-groups \
    env -i PATH=/usr/bin:/bin LC_ALL=C.UTF-8 \
    bash "$work/smoke-native.sh" "$version" "$work/user/home"

home="$work/user/home"
sha256sum "$home"/data/ing.ovenl.parchment/workspace.sqlite3* "$home/state/ing.ovenl.parchment/sync/daemon.lock" \
    > "$work/user-data.sha256"
if [[ $format == deb ]]; then
    apt-get purge -y "$name"
else
    dnf remove -y "$name"
fi
for path in "${files[@]}"; do
    if [[ -e $path || -L $path ]]; then
        echo "Package removal left $path" >&2
        exit 1
    fi
done
sha256sum --check --strict "$work/user-data.sha256"
