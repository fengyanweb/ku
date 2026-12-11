#!/usr/bin/env bash
set -euo pipefail
export RUSTUP_TOOLCHAIN=1.99.1-x86_64-unknown-linux-gnu
export PATH="$HOME/.cargo/bin:$PATH"
export KU_CC=/usr/bin/gcc KU_INTEROP_CC=/usr/bin/gcc
export DEBIAN_FRONTEND=noninteractive
root=/ku-distribution
apt-get update -qq
apt-get install -y --no-install-recommends clang
gcc -dumpmachine
clang --version
mkdir "$root/low-glibc-install" "$root/private-example"
tar -xzf "$root/out/ku-0.0.21-linux-x64-gnu.tar.gz" -C "$root/low-glibc-install"
python3 -B "$root/recipe/delivery/rust-app.py" "$root/product" "$root/low-glibc-install/x86_64-unknown-linux-gnu/ku" "$root/private-example" "$root/out/ku-0.0.21-linux-x64-gnu.tar.gz.manifest.json"
