#!/usr/bin/env bash
set -euo pipefail
export RUSTUP_TOOLCHAIN=1.99.1-x86_64-unknown-linux-gnu
export PATH="$HOME/.cargo/bin:$PATH"
export KU_CC=/usr/bin/gcc KU_INTEROP_CC=/usr/bin/gcc
export DEBIAN_FRONTEND=noninteractive
root=/ku-distribution
apt-get update -qq
mkdir -p /tmp/ku-clang/debs /tmp/ku-clang/root
cd /tmp/ku-clang/debs
apt-get download clang-11 libllvm11 libclang-cpp11 libclang-common-11-dev libz3-4 libedit2 libffi7
for package in ./*.deb; do dpkg-deb -x "$package" /tmp/ku-clang/root; done
export LD_LIBRARY_PATH="/tmp/ku-clang/root/usr/lib/x86_64-linux-gnu:/tmp/ku-clang/root/usr/lib/llvm-11/lib"
export PATH="/tmp/ku-clang/root/usr/lib/llvm-11/bin:$PATH"
rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --no-self-update
gcc -dumpmachine
clang --version
mkdir "$root/low-glibc-install" "$root/private-example"
tar -xzf "$root/out/ku-0.0.21-linux-x64-gnu.tar.gz" -C "$root/low-glibc-install"
python3 -B "$root/recipe/delivery/rust-app.py" "$root/product" "$root/low-glibc-install/x86_64-unknown-linux-gnu/ku" "$root/private-example" "$root/out/ku-0.0.21-linux-x64-gnu.tar.gz.manifest.json"
