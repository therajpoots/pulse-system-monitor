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
    case $page in
        dashboard) options=(--size 1600x900 --dashboard) ;;
        widget) options=(--board) ;;
        bar) options=(--bar) ;;
        network-window) options=(--size 1300x900 --network) ;;
        window) options=(--tab overview) ;;
    esac
    timeout 90 xvfb-run -a -s "-screen 0 1920x1080x24" "$program" --screenshot "$picture" --delay 8 "${options[@]}"
    code=$?
    # an empty screen makes a very small file
    size=$(stat -c %s "$picture" 2>/dev/null || echo 0)
    echo "$page: exit $code, picture of $size bytes"
    if [ "$code" -ne 0 ] || [ "$size" -lt 20000 ]; then
        wrong=1
    fi
done
exit $wrong
