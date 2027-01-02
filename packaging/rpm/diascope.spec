%global debug_package %{nil}
%global _lto_cflags %{nil}

Name:           diascope
Version:        0.1.5
Release:        1%{?dist}
Summary:        Private, folder-native photo and video gallery

License:        AGPL-3.0-or-later
URL:            https://github.com/novakr12/diascope
Source0:        %{name}-%{version}.tar.gz
Source1:        %{name}-%{version}-vendor.tar.zst

ExclusiveArch:  x86_64 aarch64

BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  gcc
BuildRequires:  desktop-file-utils
BuildRequires:  zstd

Requires:       hicolor-icon-theme
Requires:       libX11
Requires:       libX11-xcb
Requires:       libXcursor
Requires:       libXi
Requires:       libxkbcommon
Requires:       libxkbcommon-x11
Requires:       libwayland-client
Recommends:     /usr/bin/ffmpeg
Recommends:     /usr/bin/ffplay
Recommends:     /usr/bin/heif-dec
Recommends:     /usr/bin/heif-thumbnailer
Recommends:     xdg-utils
Recommends:     (xdg-desktop-portal or kdialog or zenity)

%description
Diascope shows a folder of photos and videos as a timeline and a folder tree,
with a full-screen viewer. The library is only read, never changed. The
gallery can also be shared as a read-only web page on the local network, or
run without a window on a server.

Video thumbnails and playback need ffmpeg, HEIC and AVIF photos need libheif.

%prep
%autosetup -n %{name}-%{version}
rm -rf ../cargo-vendor ../cargo-home
tar --zstd -xf %{SOURCE1} -C ..
mkdir -p ../cargo-home
cat > ../cargo-home/config.toml << EOF
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "$(cd ../cargo-vendor && pwd)"
EOF

%build
unset CFLAGS CXXFLAGS LDFLAGS
export CARGO_HOME="$(cd ../cargo-home && pwd)"
export CARGO_NET_OFFLINE=true
cargo build --release --locked --offline

%install
install -Dm755 target/release/diascope \
  %{buildroot}%{_bindir}/diascope
install -Dm644 packaging/linux/io.github.novakr12.Diascope.desktop \
  %{buildroot}%{_datadir}/applications/io.github.novakr12.Diascope.desktop
install -Dm644 packaging/linux/io.github.novakr12.Diascope.metainfo.xml \
  %{buildroot}%{_datadir}/metainfo/io.github.novakr12.Diascope.metainfo.xml
install -Dm644 web/icon.svg \
  %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/io.github.novakr12.Diascope.svg

%check
desktop-file-validate \
  %{buildroot}%{_datadir}/applications/io.github.novakr12.Diascope.desktop

%files
%license LICENSE
%doc README.md
%{_bindir}/diascope
%{_datadir}/applications/io.github.novakr12.Diascope.desktop
%{_datadir}/metainfo/io.github.novakr12.Diascope.metainfo.xml
%{_datadir}/icons/hicolor/scalable/apps/io.github.novakr12.Diascope.svg

%changelog
* Sat Jan 02 2027 novakr12 <novakr12@users.noreply.github.com> - 0.1.5-1
- Bug fixes and reliability improvements across scanning, sharing, video playback, and the web gallery

* Tue Dec 29 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.4-1
- Keep the search field usable in small windows

* Tue Dec 29 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.3-1
- Bug fixes and small improvements
* Mon Dec 28 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.2-1
- New Settings panel: appearance, grid density, memory cache mode, video options,
  share port and cache cleanup
* Mon Dec 28 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.1-1
- Faster HEIC and GPU video pipeline, balanced LRU caches, read-only Share hardening
* Sun Dec 27 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.0-1
- Initial release of Diascope
