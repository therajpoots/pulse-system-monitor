#!/bin/sh
# Makes the package for Alpine Linux, as root of an Alpine container.
# usage: build-apk.sh [<version> [<tag on GitHub>]]
# Leaves pulse-linux-x86_64.apk.
set -eu
version=${1:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)}
tag=${2:-}
name=pulse-system-monitor
here=$PWD
work=/home/builder/pulse
source=$name-$version.tar.gz

id builder >/dev/null 2>&1 || adduser -D builder
addgroup builder abuild
mkdir -p "$work" /var/cache/distfiles
if [ -n "$tag" ]; then
    curl -fsSL --retry 5 --retry-all-errors -o "$work/$source" "https://github.com/therajpoots/$name/archive/refs/tags/$tag.tar.gz"
else
    # what is here, packed the way GitHub does it
    mkdir "/tmp/$name-$version"
    tar --exclude=./.git --exclude=./target -cf - . | tar -xf - -C "/tmp/$name-$version"
    tar -czf "$work/$source" -C /tmp "$name-$version"
fi
fingerprint=$(sha512sum "$work/$source" | cut -d ' ' -f 1)
sed -e "s/^pkgver=.*/pkgver=$version/" -e "s/^SKIP /$fingerprint /" installer/alpine/APKBUILD > "$work/APKBUILD"
# the file is there already
cp "$work/$source" /var/cache/distfiles/
chgrp -R abuild /var/cache/distfiles
chmod -R g+w /var/cache/distfiles
chown -R builder "$work"

# a signature that nobody knows: the package is installed with --allow-untrusted
echo 'permit nopass :abuild' > /etc/doas.d/abuild.conf
su builder -c "abuild-keygen -a -n -i && cd $work && abuild -r -P /home/builder/packages"
find /home/builder/packages -name "$name-$version-r0.apk" -exec cp {} "$here/pulse-linux-x86_64.apk" \;
ls -l "$here/pulse-linux-x86_64.apk"
