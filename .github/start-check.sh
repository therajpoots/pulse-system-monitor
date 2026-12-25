#!/usr/bin/env bash
# Starts the program on a screen that nobody sees, lets it draw its pages and keeps the pictures.
# usage: start-check.sh <program> <folder for the pictures> [page ...]
set -u
program=$(realpath "$1")
folder=$2
shift 2
mkdir -p "$folder"
folder=$(realpath "$folder")
pages=("$@")
[ ${#pages[@]} -gt 0 ] || pages=(overview)

export LIBGL_ALWAYS_SOFTWARE=1
unset WAYLAND_DISPLAY
wrong=0
for page in "${pages[@]}"; do
    picture="$folder/$page.png"
    rm -f "$picture"
    options=(--size 1600x900 --tab "$page")
    wait=8
    # what is behind a click, at the place of its button
    unset PULSE_TEST_INPUT
    case $page in
        commands) options=(--size 1600x900 --tab processes); export PULSE_TEST_INPUT="4 click 1387,584" ;;
        end) options=(--size 1600x900 --tab processes); export PULSE_TEST_INPUT="4 click 1198,584" ;;
        limits) options=(--size 1600x900 --tab processes); export PULSE_TEST_INPUT="4 click 1524,805" ;;
        close) options=(--size 1600x900 --tab overview); export PULSE_TEST_INPUT="4 click 1579,24" ;;
        bench-pc) options=(--size 1600x900 --bench cpu,ram --pi-seconds 3); wait=55 ;;
        bench-net) options=(--size 1600x900 --bench storage,lan,web); wait=45 ;;
        dashboard) options=(--size 1600x900 --dashboard) ;;
        widget) options=(--board) ;;
        bar) options=(--bar) ;;
        network-window) options=(--size 1300x900 --network) ;;
        window) options=(--tab overview) ;;
    esac
    timeout 120 xvfb-run -a -s "-screen 0 1920x1080x24" "$program" --screenshot "$picture" --delay $wait "${options[@]}"
    code=$?
    # an empty screen makes a very small file
    size=$(stat -c %s "$picture" 2>/dev/null || echo 0)
    echo "$page: exit $code, picture of $size bytes"
    if [ "$code" -ne 0 ] || [ "$size" -lt 20000 ]; then
        wrong=1
    fi
done
exit $wrong
