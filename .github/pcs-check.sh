#!/usr/bin/env bash
# A server without a screen shows itself, and a Pulse with a window finds it, adds it and looks at it.
# The server is a container of its own, without any library of a desktop. Needs docker and xvfb.
# usage: pcs-check.sh <program> <folder for the picture>
set -eu
program=$(realpath "$1")
mkdir -p "$2"
folder=$(realpath "$2")
said=$folder/server.txt
server=pulse-server

docker rm -f $server >/dev/null 2>&1 || true
docker run -d --name $server --hostname TRAINER -v "$program:/pulse:ro" ubuntu:24.04 /pulse --share
trap 'docker rm -f $server >/dev/null 2>&1' EXIT
for try in $(seq 40); do
    docker logs $server > "$said" 2>&1
    code=$(awk '$1 == "Code" { print $2 }' "$said")
    [ -z "$code" ] || break
    sleep 0.5
done
cat "$said"
[ -n "$code" ] || { echo "the server says no code"; exit 1; }

export LIBGL_ALWAYS_SOFTWARE=1 XDG_DATA_HOME="$folder/data"
# "Add a PC", the one that answered, its code, "Add it"
export PULSE_TEST_INPUT="4 click 617,356; 8.5 click 1040,328; 9.5 click 1159,465; 10 type $code; 11.5 click 870,496"
timeout 120 xvfb-run -a -s "-screen 0 1920x1080x24" "$program" --screenshot "$folder/my-pcs.png" --delay 20 --size 1300x800 --pcs
docker logs $server > "$said" 2>&1
tail -n 3 "$said"
grep -q 'looks at this PC' "$said"
