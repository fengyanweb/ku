#!/usr/bin/env bash
set -euo pipefail
root=/ku-distribution
export PATH="/ku-tools/powershell:$HOME/.cargo/bin:$PATH"
export RUSTUP_TOOLCHAIN=1.99.1-x86_64-unknown-linux-gnu
git config --global --add safe.directory "$root/product"
curl --fail --silent --show-error --location --retry 2 https://github.com/PowerShell/PowerShell/releases/download/v7.4.13/powershell-7.4.13-linux-x64.tar.gz -o /tmp/pwsh.tar.gz
echo '59e5df675dacbfe45374c32c1bf2480168a33243423c9b19252d0476fd1b748c  /tmp/pwsh.tar.gz' | sha256sum -c -
mkdir -p /ku-tools/powershell
tar xzf /tmp/pwsh.tar.gz -C /ku-tools/powershell
chmod +x /ku-tools/powershell/pwsh
pwsh -NoProfile -Command '$PSVersionTable.PSVersion.ToString()'
mkdir -p "$root/out"
python3 -B "$root/recipe/delivery/make-sdk.py" "$root/product" x86_64-unknown-linux-gnu "$root/built/sdk"
python3 -B "$root/recipe/delivery/pack.py" pack "$root/product" x86_64-unknown-linux-gnu "$root/built/sdk" "$root/out"
mkdir "$root/low-glibc-install"
tar -xzf "$root/out/ku-0.0.21-linux-x64-gnu.tar.gz" -C "$root/low-glibc-install"
export KU_CC=/usr/bin/gcc KU_INTEROP_CC=/usr/bin/gcc
/usr/bin/gcc -dumpmachine
python3 -B "$root/recipe/delivery/rust-app.py" "$root/product" "$root/low-glibc-install/x86_64-unknown-linux-gnu/ku" "$root/out"
