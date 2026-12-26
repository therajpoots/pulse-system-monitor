#!/usr/bin/env bash
# Makes the package for Arch Linux, Manjaro and EndeavourOS. Runs as root of an Arch container.
# usage: build-arch.sh [<version> [<tag on GitHub>]]
# Leaves pulse-linux-x86_64.pkg.tar.zst, and the PKGBUILD with its version and the fingerprint of the source.
set -eu
version=${1:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}
tag=${2:-}
name=pulse-system-monitor
here=$PWD
work=$(mktemp -d)
source=$name-$version.tar.gz

if [ -n "$tag" ]; then
    # the same file that everybody gets who builds it at home
    curl -fsSL --retry 5 --retry-all-errors -o "$work/$source" "https://github.com/therajpoots/$name/archive/refs/tags/$tag.tar.gz"
else
    # what is here, packed the way GitHub does it
    tar --exclude=./.git --exclude=./target --transform "s,^\.,$name-$version," -czf "$work/$source" .
fi
fingerprint=$(sha256sum "$work/$source" | cut -d ' ' -f 1)
sed -e "s/^pkgver=.*/pkgver=$version/" -e "s/^sha256sums=.*/sha256sums=('$fingerprint')/" installer/arch/PKGBUILD > "$work/PKGBUILD"

# makepkg refuses to work as root, and asks for root only to fetch what the package needs
id -u builder >/dev/null 2>&1 || useradd -m builder
echo 'builder ALL=(ALL) NOPASSWD: /usr/bin/pacman' > /etc/sudoers.d/builder
chown -R builder "$work"
chmod 755 "$work"
(cd "$work" && runuser -u builder -- env HOME=/home/builder makepkg --syncdeps --noconfirm)

cp "$work/$name-$version-1-x86_64.pkg.tar.zst" "$here/pulse-linux-x86_64.pkg.tar.zst"
cp "$work/PKGBUILD" "$here/PKGBUILD"
ls -l "$here/pulse-linux-x86_64.pkg.tar.zst"
if command -v namcap >/dev/null; then
    namcap "$here/PKGBUILD" "$here/pulse-linux-x86_64.pkg.tar.zst" || true
fi
