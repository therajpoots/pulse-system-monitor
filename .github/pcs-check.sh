#!/usr/bin/env bash
# A server without a screen shows itself, and a Pulse with a window finds it, adds it and looks at it: first
# in the same network, then by its code alone, with a mailbox of our own in the place of ntfy.
# The servers are containers of their own, without any library of a desktop. Needs docker, python3 and xvfb.
# usage: pcs-check.sh <program> <folder for the pictures>
set -eu
program=$(realpath "$1")
mkdir -p "$2"
folder=$(realpath "$2")
here=$(dirname "$(realpath "$0")")
work=$(mktemp -d)
export LIBGL_ALWAYS_SOFTWARE=1
trap 'docker rm -f pulse-near pulse-far >/dev/null 2>&1; kill $(jobs -p) 2>/dev/null' EXIT

# shown <name> <image> <what it is started with>: starts a server and reads its code
shown() {
    local name=$1 image=$2
    shift 2
    docker rm -f "$name" >/dev/null 2>&1 || true
    docker run -d --name "$name" --hostname TRAINER -v "$program:/pulse:ro" -v "$work/$name:/root/.local/share/pulse" "$image" /pulse "$@" >/dev/null
    code=
    for _ in $(seq 40); do
        code=$(docker logs "$name" 2>/dev/null | awk '$1 == "Code" { print $2 }')
        [ -z "$code" ] || break
        sleep 0.5
    done
    docker logs "$name"
    [ -n "$code" ] || { echo "the server says no code"; exit 1; }
}

# looks <picture> <what the pointer and the keys do>
looks() {
    XDG_DATA_HOME="$work/$1" PULSE_TEST_INPUT="$2" timeout 120 xvfb-run -a -s "-screen 0 1920x1080x24" "$program" --screenshot "$folder/$1.png" --delay 20 --size 1300x800 --pcs
}

# seen_by_somebody <name>: whether the server says that it is looked at
seen_by_somebody() {
    docker logs "$1" 2>&1 | tail -n 3
    docker logs "$1" 2>&1 | grep 'looks at this PC' > "$work/seen.txt"
}

echo "=== in the same network"
shown pulse-near ubuntu:24.04 --share
# "Add a PC", the one that answered, its code, "Add it"
looks my-pcs "4 click 617,400; 8.5 click 1040,432; 9.5 click 1159,570; 10 type $code; 11.5 click 871,638"
seen_by_somebody pulse-near

echo "=== by its code alone"
post=http://$(docker network inspect bridge -f '{{(index .IPAM.Config 0).Gateway}}'):8099
python3 "$here/post_office.py" 8099 &
mkdir -p "$work/pulse-far" "$work/my-pcs-far/pulse"
echo "far_server=$post" > "$work/pulse-far/settings.txt"
echo "far_server=$post" > "$work/my-pcs-far/pulse/settings.txt"
sleep 1
# this way needs curl, and nothing else
shown pulse-far buildpack-deps:24.04-curl --share --internet
# "Add a PC", "Over the internet", its code, "Add it"
looks my-pcs-far "4 click 617,400; 6 click 1019,290; 7.5 click 1159,425; 8 type $code; 9.5 click 871,457"
seen_by_somebody pulse-far
grep -q '(internet)' "$work/seen.txt"
