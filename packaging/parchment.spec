%global debug_package %{nil}
# Avoid generating full Rust debug data that would be stripped from the RPM.
%global rustflags_debuginfo 0
%global cargo_release_env CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1

Name:           parchment
Version:        %{upstream_version}
Release:        1%{?dist}
Summary:        Local notebook with editable blocks and database views
# MIT covers the application. The package also ships dependency code and assets.
License:        MIT AND Apache-2.0 AND BSD-2-Clause AND BSD-3-Clause AND ISC AND Unicode-3.0 AND Zlib AND (Apache-2.0 WITH LLVM-exception) AND CC-BY-4.0 AND CDLA-Permissive-2.0 AND MPL-2.0 AND OFL-1.1 AND Bitstream-Vera AND Ubuntu-font-1.0
URL:            https://ovenl.ing/parchment/
Source0:        %{name}-%{version}.tar.gz
ExclusiveArch:  x86_64
BuildRequires:  gcc gcc-c++ make pkgconf-pkg-config python3
BuildRequires:  openssl-devel libfido2-devel fontconfig-devel cairo-devel cairo-gobject-devel
BuildRequires:  pango-devel wayland-devel libxkbcommon-devel libX11-devel libglvnd-devel
Requires:       libwayland-client libwayland-cursor libxkbcommon libxkbcommon-x11 libglvnd-egl libglvnd-glx
Requires:       libwayland-egl libX11-xcb libxcb
Requires:       libX11 libXcursor libXi libXrandr libXrender libXfixes dejavu-sans-fonts
Requires:       poppler-utils /usr/bin/secret-tool /usr/bin/notify-send /usr/bin/paplay xdg-utils
Recommends:     ffmpeg-free

%description
Write notes and organize pages in offline workspaces. Includes quick
capture, encrypted storage and an optional per-user LAN sync daemon.

%prep
%setup -q

%build
%{cargo_release_env} cargo build --frozen --release --workspace --bins --features native-package

%install
bash packaging/install-native.sh "%{buildroot}"

%check
%{cargo_release_env} cargo test --frozen --release -p parchment-core -p parchment-sync -p parchmentd --features rusqlite/bundled-sqlcipher -- --test-threads=1

%files
%license %{_docdir}/%{name}/copyright
%license %{_docdir}/%{name}/licenses/
%doc %{_docdir}/%{name}/README.md
%{_bindir}/parchment
%{_bindir}/parchmentd
%{_prefix}/lib/systemd/user/parchmentd.service
%{_datadir}/applications/ing.ovenl.parchment.desktop
%{_datadir}/icons/hicolor/*/apps/ing.ovenl.parchment.*
