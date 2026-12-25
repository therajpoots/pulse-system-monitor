#!/usr/bin/env bash
# Builds the program for Linux inside the container with the old system libraries.
set -eu
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --quiet --profile minimal --default-toolchain stable
. "$HOME/.cargo/env"
rustc -Vv
cargo build --release --locked
cp target/release/pulse pulse-linux-x86_64
ls -l pulse-linux-x86_64
echo "needs at least: $(objdump -T pulse-linux-x86_64 | grep -o 'GLIBC_[0-9.]*' | sort -Vu | tail -1)"
