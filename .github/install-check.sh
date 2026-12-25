#!/bin/sh
# Tries install.sh on a fresh distribution. usage, as root of a container: install-check.sh <folder with this repository>
set -eu
here=$1
export DEBIAN_FRONTEND=noninteractive

# a screen that nobody sees, and what draws on it
if command -v apt-get >/dev/null; then
    apt-get update -q >/dev/null
    apt-get install -y -q --no-install-recommends curl ca-certificates xvfb xauth libgl1-mesa-dri >/dev/null
elif command -v dnf >/dev/null; then
    dnf install -y -q xorg-x11-server-Xvfb mesa-dri-drivers >/dev/null
elif command -v pacman >/dev/null; then
    pacman -Syu --noconfirm --needed xorg-server-xvfb >/dev/null
elif command -v zypper >/dev/null; then
    zypper -n -q install xorg-x11-server-Xvfb xvfb-run Mesa-dri >/dev/null
fi

export HOME=/tmp/home
export PATH="$HOME/.local/bin:$PATH"
mkdir -p "$HOME"
program=$HOME/.local/bin/pulse-system-monitor

sh "$here/install.sh" | tee /tmp/said
# the line it gives when libraries are missing has to be the right one
if line=$(grep '^  sudo ' /tmp/said); then
    line=$(echo "$line" | sed 's/^  sudo //; s/ install / install -y /; s/pacman -S /pacman -S --noconfirm /')
    echo "--- $line"
    $line >/dev/null
    sh "$here/install.sh" | tee /tmp/said
    if grep -q 'missing' /tmp/said; then exit 1; fi
fi
grep -q 'Start it from the menu of your desktop, or with: pulse-system-monitor' /tmp/said
test -s "$HOME/.local/share/icons/hicolor/128x128/apps/pulse-system-monitor.png"
grep -q "^Exec=\"$program\"" "$HOME/.local/share/applications/pulse-system-monitor.desktop"

bash "$here/.github/start-check.sh" "$program" "$here/pictures" overview

sh "$here/install.sh" --remove
test ! -e "$program"
test ! -e "$HOME/.local/share/applications/pulse-system-monitor.desktop"
echo 'it comes, starts and goes'
