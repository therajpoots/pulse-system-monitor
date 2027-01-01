#!/bin/sh
# Installs Pulse on a fresh distribution with the very commands of the README, starts it and removes it.
# usage, as root of a container: distro-check.sh <folder with this repository> <block of the README>
# PULSE_RELEASE: where the files are before they are released.
set -eu
here=$1
block=$2
name=pulse-system-monitor
export DEBIAN_FRONTEND=noninteractive
. /etc/os-release
echo "=== $PRETTY_NAME, block \"$block\""

# The distribution's own servers have to answer first. When they do not, that says nothing about
# Pulse: the log says so, and a release does not wait for them.
catalogue() {
    if command -v apt-get >/dev/null; then
        apt-get update -q -o APT::Update::Error-Mode=any
    elif command -v dnf >/dev/null; then
        dnf -q makecache
    elif command -v zypper >/dev/null; then
        zypper -n -q refresh
    elif command -v pacman >/dev/null; then
        pacman -Syy --noconfirm
    elif command -v xbps-install >/dev/null; then
        xbps-install -S
    elif command -v apk >/dev/null; then
        apk update -q
    fi
}
tries=0
until catalogue > /tmp/catalogue.txt 2>&1; do
    tries=$((tries + 1))
    tail -n 2 /tmp/catalogue.txt
    if [ "$tries" -ge 5 ]; then
        echo "::warning title=$PRETTY_NAME not checked::Its own download servers do not answer at the moment."
        exit 0
    fi
    # Rocky Linux: its list of mirrors can be empty while its main server is there
    for source in /etc/yum.repos.d/rocky*.repo; do
        [ -e "$source" ] || continue
        echo "--- $source: from the main server"
        sed -i -e 's/^mirrorlist=/#mirrorlist=/' -e 's/^#baseurl=/baseurl=/' "$source"
    done
    sleep 20
done

# a desktop has these, a small container does not
if command -v apt-get >/dev/null; then
    apt-get update -q >/dev/null
    apt-get install -y -q --no-install-recommends wget ca-certificates >/dev/null
elif command -v pacman >/dev/null; then
    pacman -Syu --noconfirm >/dev/null 2>&1 || pacman -Syu --noconfirm
elif command -v xbps-install >/dev/null; then
    xbps-install -Syu xbps >/dev/null
    xbps-install -Syu >/dev/null
    xbps-install -Sy curl >/dev/null
elif command -v zypper >/dev/null; then
    zypper -n -q install findutils >/dev/null
fi
sudo() { "$@"; }
doas() { "$@"; }

# the block of commands that follows this mark
commands=$(sed -n "/^<!-- $block -->\$/,/^\`\`\`\$/p" "$here/README.md" | sed -e '/^<!--/d' -e '/^```/d')
[ -n "$commands" ] || { echo "the README has no block $block"; exit 1; }
if [ -n "${PULSE_RELEASE:-}" ]; then
    commands=$(printf '%s\n' "$commands" | sed -e "s#https://github.com/[^ ]*/releases/latest/download#$PULSE_RELEASE#g" -e "s#^(curl .*install.sh) | sh#sh $here/install.sh#")
fi
echo "--- $commands"
export HOME=/tmp/home
mkdir -p "$HOME" /tmp/work
cd /tmp/work
eval "$commands"
export PATH="$PATH:$HOME/.local/bin"
program=$(command -v $name)
echo "--- $program"

# everything it loads has to be there now, also what it only opens later
if [ "$ID" != alpine ]; then
    if command -v ldd >/dev/null && ldd "$program" | grep 'not found'; then exit 1; fi
    known=$(ldconfig -p 2>/dev/null) || known=
    [ -n "$known" ] || known=$(ls /usr/lib /usr/lib64)
    for library in libX11.so.6 libXcursor.so.1 libXi.so.6 libXrandr.so.2 libxkbcommon.so.0 libxkbcommon-x11.so.0 libwayland-client.so.0; do
        case $known in *"$library"*) ;; *) echo "$library is missing"; exit 1 ;; esac
    done
    case $known in *libEGL.so.1* | *libGL.so.1*) ;; *) echo 'OpenGL is missing'; exit 1 ;; esac
fi

# in the menu of the desktop, with its picture
entries() { find /usr/share/applications "$HOME/.local/share/applications" -name "$name.desktop" 2>/dev/null; }
[ -n "$(entries)" ] || { echo 'it is not in the menu'; exit 1; }
[ -n "$(find /usr/share/icons "$HOME/.local/share/icons" \( -name "$name.png" -o -name "$name.svg" \) 2>/dev/null)" ] || { echo 'it has no picture'; exit 1; }

# without a screen
timeout 12 "$program" --share > /tmp/shared.txt 2>&1 || true
cat /tmp/shared.txt
grep -q '^  Code' /tmp/shared.txt

# on a screen that nobody sees; some distributions have no such screen to install
if command -v apt-get >/dev/null; then
    apt-get install -y -q --no-install-recommends xvfb xauth libgl1-mesa-dri >/dev/null
elif command -v dnf >/dev/null; then
    dnf install -y -q xorg-x11-server-Xvfb mesa-dri-drivers xauth >/dev/null 2>&1 || true
elif command -v zypper >/dev/null; then
    zypper -n -q install xorg-x11-server-Xvfb xvfb-run Mesa-dri >/dev/null
elif command -v pacman >/dev/null; then
    pacman -S --noconfirm --needed xorg-server-xvfb mesa >/dev/null 2>&1
elif command -v apk >/dev/null; then
    apk add -q bash xvfb-run mesa-dri-gallium coreutils
elif command -v xbps-install >/dev/null; then
    xbps-install -Sy bash xorg-server-xvfb xvfb-run mesa-dri xauth >/dev/null
fi
if command -v xvfb-run >/dev/null; then
    bash "$here/.github/start-check.sh" "$program" "$here/pictures" overview
else
    echo 'there is no screen without a monitor on this distribution; the window was not opened'
fi

if command -v apt-get >/dev/null && dpkg -s $name >/dev/null 2>&1; then
    apt-get remove -y -q $name >/dev/null
elif command -v rpm >/dev/null && rpm -q $name >/dev/null 2>&1; then
    rpm -e $name
elif command -v pacman >/dev/null && pacman -Q $name >/dev/null 2>&1; then
    pacman -R --noconfirm $name >/dev/null
elif command -v apk >/dev/null; then
    apk del -q $name
else
    sh "$here/install.sh" --remove
fi
test ! -e "$program"
[ -z "$(entries)" ]
echo "=== $PRETTY_NAME: installed with everything it needs, started and removed"
