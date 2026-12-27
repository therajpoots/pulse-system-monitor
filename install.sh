#!/bin/sh
# Puts Pulse on any x86-64 Linux, for the present user, with everything it needs:
#
#   curl -fsSL https://raw.githubusercontent.com/therajpoots/pulse-system-monitor/main/install.sh | sh
#
# Without curl it is "wget -qO-" in the place of "curl -fsSL". The same line brings the newest version
# later. Only when a library is missing does it ask for the password, and lets the package manager of
# the system install it. This takes Pulse away again:
#
#   curl -fsSL https://raw.githubusercontent.com/therajpoots/pulse-system-monitor/main/install.sh | sh -s -- --remove
set -eu

name=pulse-system-monitor
project=therajpoots/$name
file=pulse-linux-x86_64
release=${PULSE_RELEASE:-https://github.com/$project/releases/latest/download}
pictures=https://raw.githubusercontent.com/$project/main/assets/linux

programs=$HOME/.local/bin
share=${XDG_DATA_HOME:-$HOME/.local/share}
entry=$share/applications/$name.desktop
icons=$share/icons/hicolor

say() { printf '%s\n' "$*"; }
fail() { printf 'Pulse was not installed: %s\n' "$*" >&2; exit 1; }
there() { command -v "$1" >/dev/null 2>&1; }

# what only an administrator may do
as_root() {
    if [ "$(id -u)" = 0 ]; then
        "$@"
    elif there sudo; then
        sudo "$@"
    elif there doas; then
        doas "$@"
    else
        return 1
    fi
}

# get <address> <file>
get() {
    if there curl; then
        curl -fsSL --retry 2 -o "$2" "$1"
    elif there wget; then
        wget -q -O "$2" "$1"
    else
        fail 'curl or wget is needed.'
    fi
}

# load <file of the release>, into the folder for work, and look whether it is the one that was released
load() {
    say "Loading Pulse from GitHub ..."
    get "$release/$1" "$work/$1" || fail 'the file could not be loaded.'
    get "$release/SHA256SUMS.txt" "$work/sums" || fail 'the list of fingerprints could not be loaded.'
    wanted=
    while read -r sum named; do
        [ "${named#\*}" != "$1" ] || wanted=$sum
    done < "$work/sums"
    found=$(sha256sum "$work/$1" | cut -d ' ' -f 1)
    [ -n "$wanted" ] && [ "$wanted" = "$found" ] || fail 'the file is not the one that was released. Please try again.'
}

# the menu of the desktop reads its entries again
refresh() {
    ! there update-desktop-database || update-desktop-database -q "$share/applications" 2>/dev/null || true
    ! there gtk-update-icon-cache || gtk-update-icon-cache -q -t "$icons" 2>/dev/null || true
}

remove() {
    if there apk && apk info -e $name >/dev/null 2>&1; then
        as_root apk del $name
    fi
    rm -f "$programs/$name" "$entry" "$icons/scalable/apps/$name.svg"
    rm -f "$icons/48x48/apps/$name.png" "$icons/128x128/apps/$name.png" "$icons/256x256/apps/$name.png"
    refresh
    say 'Pulse is gone. Its settings and its history still lie in '"$share/pulse"'; delete that folder to forget them, too.'
}

# which of the libraries that a desktop has are missing
missing_libraries() {
    known=$(PATH="$PATH:/sbin:/usr/sbin" ldconfig -p 2>/dev/null) || known=
    # not every system keeps a list of its libraries
    [ -n "$known" ] || known=$(ls /lib /lib64 /usr/lib /usr/lib64 /usr/lib/x86_64-linux-gnu 2>/dev/null) || true
    [ -n "$known" ] || return 0
    for library in libX11.so.6 libXcursor.so.1 libXi.so.6 libXrandr.so.2 libxkbcommon.so.0 libxkbcommon-x11.so.0 libwayland-client.so.0; do
        case $known in *"$library"*) ;; *) printf ' %s' "$library" ;; esac
    done
    case $known in *libGL.so.1* | *libEGL.so.1*) ;; *) printf ' libGL.so.1' ;; esac
}

# the package manager brings what is missing, and two small tools: messages on the desktop, the name of the Wi-Fi
libraries() {
    missing=$(missing_libraries)
    [ -n "$missing" ] || return 0
    say "These libraries are missing on this system:$missing"
    if there apt-get; then
        set -- apt-get install -y libgl1 libegl1 libx11-6 libxcursor1 libxi6 libxrandr2 libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 libnotify-bin iw
        as_root apt-get update -q >/dev/null 2>&1 || true
    elif there dnf; then
        set -- dnf install -y libglvnd-glx libglvnd-egl mesa-dri-drivers libX11 libXcursor libXi libXrandr libxkbcommon libxkbcommon-x11 libwayland-client libnotify iw
    elif there pacman; then
        set -- pacman -S --needed --noconfirm libglvnd mesa libx11 libxcursor libxi libxrandr libxkbcommon libxkbcommon-x11 wayland libnotify iw
    elif there zypper; then
        set -- zypper --non-interactive install Mesa-libGL1 Mesa-libEGL1 Mesa-dri libX11-6 libXcursor1 libXi6 libXrandr2 libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 libnotify-tools iw
    elif there xbps-install; then
        set -- xbps-install -Sy libglvnd mesa-dri libX11 libXcursor libXi libXrandr libxkbcommon libxkbcommon-x11 wayland libnotify iw
    else
        say 'Please install them with the package manager of this system.'
        return 0
    fi
    say "The package manager installs them, it may ask for your password: $*"
    if as_root "$@" && [ -z "$(missing_libraries)" ]; then
        say 'Everything Pulse needs is there now.'
    else
        say 'That did not work. Please run this as administrator, or look for them in the package manager:'
        say "  $*"
    fi
}

# Alpine and its relatives have no glibc, but a package of their own
install_apk() {
    there apk || fail 'it needs glibc, which this distribution (one with musl) does not have.'
    load $file.apk
    say 'The package manager installs it with everything it needs; it may ask for your password.'
    as_root apk add --allow-untrusted "$work/$file.apk" || fail 'apk did not install it. The package lists have to contain "community", see /etc/apk/repositories.'
    say "Pulse is installed. Start it from the menu of your desktop, or with: $name"
}

install_it() {
    [ "$(uname -s)" = Linux ] || fail 'this is not Linux. For Windows there is Pulse.exe on the page of the project.'
    case $(uname -m) in
        x86_64 | amd64) ;;
        *) fail "there is no file for $(uname -m) yet, only for x86-64. It can be built from its source." ;;
    esac
    [ ! -e /etc/NIXOS ] || fail "NixOS runs it with: nix run github:$project"
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    trap 'exit 1' HUP INT TERM
    libc=$(getconf GNU_LIBC_VERSION 2>/dev/null | cut -d ' ' -f 2) || libc=
    if [ -z "$libc" ]; then
        install_apk
        return
    fi
    oldest=$(printf '%s\n2.28\n' "$libc" | sort -t . -k 1,1n -k 2,2n | head -n 1)
    [ "$oldest" = 2.28 ] || fail "it needs glibc 2.28 or later, and here is $libc."

    load $file
    mkdir -p "$programs" "$share/applications"
    chmod 755 "$work/$file"
    # beside its place first: a Pulse that runs keeps its old file until it ends
    cp "$work/$file" "$programs/.$name.new"
    mv -f "$programs/.$name.new" "$programs/$name"

    # its picture for the menu; the ready-made sizes are for desktops that cannot draw one from lines
    mkdir -p "$icons/scalable/apps"
    cat > "$icons/scalable/apps/$name.svg" <<'END'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256">
<rect width="256" height="256" rx="60" fill="#2e374a"/>
<rect x="8" y="8" width="240" height="240" rx="52" fill="#111620"/>
<path d="M30 140h53l14-62 25 121 26-91 19 32h59" fill="none" stroke="#76b900" stroke-width="25" stroke-linejoin="round"/>
</svg>
END
    for size in 48 128 256; do
        if get "$pictures/$size.png" "$work/$size.png" 2>/dev/null; then
            mkdir -p "$icons/${size}x$size/apps"
            cp "$work/$size.png" "$icons/${size}x$size/apps/$name.png"
        fi
    done
    cat > "$entry" <<END
[Desktop Entry]
Type=Application
Name=Pulse
GenericName=System Monitor
Comment=What this computer is really doing
Exec="$programs/$name"
Icon=$name
Terminal=false
Categories=System;Monitor;
Keywords=cpu;gpu;memory;network;temperature;battery;process;task;benchmark;
StartupNotify=true
END
    refresh

    say "Pulse is installed: $programs/$name"
    libraries
    case ":$PATH:" in
        *":$programs:"*) say "Start it from the menu of your desktop, or with: $name" ;;
        *) say "Start it from the menu of your desktop, or with: $programs/$name" ;;
    esac
}

# at the end, so that a file that arrived only in part does nothing
case ${1:-} in
    --remove) remove ;;
    '') install_it ;;
    *) fail "the option $1 is not known; there is only --remove." ;;
esac
