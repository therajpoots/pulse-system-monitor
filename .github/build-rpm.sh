#!/usr/bin/env bash
# Makes the package for Fedora, RHEL, Rocky Linux, AlmaLinux, CentOS and openSUSE. Needs rpmbuild.
# usage: build-rpm.sh [<program> [<version> [<package.rpm>]]]
set -eu
program=$(realpath "${1:-target/release/pulse}")
version=${2:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}
package=${3:-pulse-linux-x86_64.rpm}
name=pulse-system-monitor
here=$PWD
top=$(mktemp -d)
trap 'rm -rf "$top"' EXIT

cat > "$top/$name.spec" <<END
%global debug_package %{nil}
%global _build_id_links none
# the program goes in as it was built and tested
%global __os_install_post %{nil}
# every rpm of the last ten years can read this
%global _binary_payload w6.xzdio

Name: $name
Version: $version
Release: 1
Summary: System monitor for graphics card, processor, network, drives and battery
License: MIT
URL: https://github.com/therajpoots/$name
ExclusiveArch: x86_64
# These are loaded when the window opens, so rpm does not see them. They are asked for by the names of
# their files, because every distribution calls the packages differently.
Requires: libEGL.so.1()(64bit)
Requires: libGL.so.1()(64bit)
Requires: libX11.so.6()(64bit)
Requires: libXcursor.so.1()(64bit)
Requires: libXi.so.6()(64bit)
Requires: libXrandr.so.2()(64bit)
Requires: libwayland-client.so.0()(64bit)
Requires: libxkbcommon.so.0()(64bit)
Requires: libxkbcommon-x11.so.0()(64bit)
Requires: /usr/bin/curl
Requires: hicolor-icon-theme
Recommends: /usr/bin/notify-send
Recommends: iw

%description
Pulse shows what the computer is really doing: load, memory and temperature of
graphics cards also while an AI model trains, a day of history, who talks to
whom on the network, where the space on the drives went, and benchmarks.

%install
install -Dm755 "$program" "%{buildroot}/usr/bin/$name"
install -Dm644 "$here/assets/linux/$name.desktop" "%{buildroot}/usr/share/applications/$name.desktop"
for size in 48 128 256; do
    install -Dm644 "$here/assets/linux/\$size.png" "%{buildroot}/usr/share/icons/hicolor/\${size}x\$size/apps/$name.png"
done
install -Dm644 "$here/LICENSE" "%{buildroot}/usr/share/licenses/$name/LICENSE"

%files
/usr/bin/$name
/usr/share/applications/$name.desktop
/usr/share/icons/hicolor/*/apps/$name.png
/usr/share/licenses/$name
END
rpmbuild -bb --target x86_64 --define "_topdir $top" "$top/$name.spec"
cp "$top/RPMS/x86_64/$name-$version-1.x86_64.rpm" "$package"
rpm -qp --info --requires --list "$package"
