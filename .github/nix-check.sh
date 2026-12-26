#!/bin/sh
# Builds Pulse the way "nix run" does and starts it. Runs in the container nixos/nix, in the folder of the
# repository, and leaves flake.lock and a picture.
set -eu
export NIX_CONFIG='experimental-features = nix-command flakes'
git config --global --add safe.directory '*'
# a flake only sees what git knows
git add -N flake.nix
nix build -L .#default
program=$(readlink -f result)/bin/pulse-system-monitor
timeout 12 "$program" --share > /tmp/shared.txt 2>&1 || true
cat /tmp/shared.txt
grep -q '^  Code' /tmp/shared.txt

# NixOS has the drivers in a place of its own; here Mesa stands in for them
mesa=$(nix build --inputs-from . --no-link --print-out-paths nixpkgs#mesa | head -n 1)
export LIBGL_DRIVERS_PATH="$mesa/lib/dri" GBM_BACKENDS_PATH="$mesa/lib/gbm" LD_LIBRARY_PATH="$mesa/lib"
export __EGL_VENDOR_LIBRARY_FILENAMES="$mesa/share/glvnd/egl_vendor.d/50_mesa.json" __GLX_VENDOR_LIBRARY_NAME=mesa
nix shell --inputs-from . nixpkgs#xvfb-run nixpkgs#bash nixpkgs#coreutils --command \
    bash .github/start-check.sh "$program" pictures overview
