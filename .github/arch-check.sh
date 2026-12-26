#!/usr/bin/env bash
# Installs the package for Arch Linux on a fresh system, starts Pulse and removes it again.
# usage, as root of an Arch container: arch-check.sh <package> <folder for the pictures>
set -eu
package=$1
pictures=$2
name=pulse-system-monitor

pacman -U --noconfirm "$package"
pacman -Qi $name
# everything the program loads has to have come with it, also what it only opens later
if ldd /usr/bin/$name | grep 'not found'; then exit 1; fi
for library in libX11.so.6 libXcursor.so.1 libXi.so.6 libXrandr.so.2 libxkbcommon.so.0 libxkbcommon-x11.so.0 libwayland-client.so.0 libEGL.so.1 libGL.so.1; do
    ldconfig -p | grep -q "$library" || { echo "$library is missing"; exit 1; }
done
test -s /usr/share/icons/hicolor/128x128/apps/$name.png
test -s /usr/share/licenses/$name/LICENSE

# a screen that nobody sees, and what draws on it
pacman -S --noconfirm --needed xorg-server-xvfb mesa desktop-file-utils >/dev/null
desktop-file-validate /usr/share/applications/$name.desktop
bash .github/start-check.sh /usr/bin/$name "$pictures" overview dashboard widget

pacman -R --noconfirm $name
test ! -e /usr/bin/$name
test ! -e /usr/share/applications/$name.desktop
echo 'it comes, starts and goes'
