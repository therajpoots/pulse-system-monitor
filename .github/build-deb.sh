#!/usr/bin/env bash
# Makes the package for Debian, Ubuntu, Linux Mint and what comes from them. usage: build-deb.sh [<program> [<version> [<package.deb>]]]
set -eu
program=${1:-target/release/pulse}
version=${2:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}
package=${3:-pulse-linux-amd64.deb}
name=pulse-system-monitor
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT

install -Dm755 "$program" "$root/usr/bin/$name"
install -Dm644 assets/linux/$name.desktop "$root/usr/share/applications/$name.desktop"
install -Dm644 LICENSE "$root/usr/share/doc/$name/copyright"
for size in 48 128 256; do
    install -Dm644 "assets/linux/$size.png" "$root/usr/share/icons/hicolor/${size}x$size/apps/$name.png"
done
mkdir -p "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<END
Package: $name
Version: $version
Section: utils
Priority: optional
Architecture: amd64
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: libc6 (>= 2.28), libgcc-s1 | libgcc1, libgl1, libegl1, libx11-6, libxcursor1, libxi6, libxrandr2, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, curl | wget, hicolor-icon-theme
Recommends: libnotify-bin, iw, xprintidle
Maintainer: therajpoots <therajpoots@users.noreply.github.com>
Homepage: https://github.com/therajpoots/pulse-system-monitor
Description: System monitor: graphics card, processor, network, drives and battery
 Pulse shows what the computer is really doing: load, memory and temperature of
 graphics cards also while an AI model trains, a day of history, who talks to
 whom on the network, where the space on the drives went, and benchmarks.
END
dpkg-deb --root-owner-group --build "$root" "$package"
dpkg-deb --info "$package"
