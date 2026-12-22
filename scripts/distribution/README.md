# Offline distribution rehearsal

Run on private native hosts with the same clean commit. These helpers have no upload or tag step. Keep verification receipts private. Only verified attachments matching the release source, version and approved digests belong in a release. The former three-target draft scripts under .github use a different archive layout and are unsuitable for these four packages.

## Prepare the builders once

Use a local Git history containing the verified packaging recipes. The exported directory must be new.

```sh
python3 -IB scripts/distribution/build.py --export-builders "$BUILDERS"
```

Add the original zlib-1.4.tar.gz and zstd-1.5.7.tar.gz source files next to the exported scripts. The pinned compression builder checks the upstream hashes. Keep these inputs outside the checkout. Provide the native host with the same sources, its local Cargo cache, Rust 1.99.1 for that host, PowerShell 7, Python 3.10+, a native C linker and its SDK. Keep the build tree separate from user projects. Use an approved local or private transfer only.

| Host target | Extra prerequisites |
| --- | --- |
| aarch64-apple-darwin | Apple Command Line Tools including otool, install_name_tool and codesign. The pinned rustc installation must include rust-objcopy. |
| x86_64-unknown-linux-gnu | glibc 2.31 build environment, GCC and GNU binutils |
| x86_64-pc-windows-msvc | x64 Visual Studio developer shell with Windows SDK, clang targeting MSVC, cl, link, dumpbin, CMake. Keep x64 MinGW-w64 GCC available separately for the Go bridge. |
| x86_64-pc-windows-gnu | GNU-host Rust, MinGW-w64 x64 GCC, matching g++, objdump, Ninja and CMake |

## Produce and check one private package on each matching OS

Set HOST to the target triple, PIN to the full source commit, BASE to a new output directory outside the checkout and BUILDERS to the pinned input directory. Use the matching Python executable on Windows. Never mix CRTs or SDKs. Build with a clean environment. Path remapping is for distribution builds only. The Apple path uses the same compact dependency graph, native archive verification and offline Runner link probe as the measured installation.

```sh
python3 -IB scripts/distribution/build.py --build "$BASE" --builders "$BUILDERS" --target "$HOST" --commit "$PIN" --version 0.0.22
```

When the accepted compiler predates the packaging helpers, pass `--source "$SOURCE"` pointing to a second clean worktree at PIN. Keep the compiler commit available in the tools repository. The script rejects changes outside the packaging, the PostgreSQL test driver and two pinned installation probes, extension and release-note files and checks both compiler source digests. A fresh same-commit rehearsal needs no additional worktree.

For private Linux and Windows builds, keep the checkout, output, Cargo and build caches under neutral paths. Use a checkout with the original file bytes, including LF endings for locked local packages. Keep compiler paths in the test installation independent of these build paths.

Keep the Linux CLI build on glibc 2.31. Run the basic installer there and run the full `--external` validation in a separate fresh prefix on a GNU/Linux x64 host with glibc 2.34 or newer. The JavaScript bridge needs the newer libc and Node.js 20+. Do not retarget the CLI to the newer host.

The private directory contains one XZ archive on Unix or ZIP on Windows, its manifest, SHA256SUMS and the review marker. Any entries in binary_path_markers block distribution. Inspect the output on the build host and pin the SHA-256 independently before the install test. ARCHIVE is an absolute path. PREFIX and PG_RESULT must be new directories. Install interop toolchains and PostgreSQL utilities in the test environment before running the complete checks.

```sh
python3 -IB scripts/distribution/verify.py "$ARCHIVE" "$PREFIX" --version 0.0.22 --commit "$PIN" --target "$HOST" --sha256 "$SHA" --external
python3 -IB scripts/distribution/pg.py "$PREFIX" "$ARCHIVE.manifest.json" "$PG_RESULT"
```

The external check also runs the file rollback tests, groups the original Unicode CSV sample and compares native output with the interpreter. It uses the optional local process bridge with an independently built child on Unix. Windows checks the documented unsupported-adapter error. Record it separately from a working subprocess test.

On Windows, append `--postgres-root "$PGROOT"` to the PG command, using the installed PostgreSQL tools directory's parent. For MinGW also append `--builders "$BUILDERS"`. Use an ASCII-only temporary directory for dlltool, alongside the separate Unicode installation test. The GNU adapter needs dlltool next to x64 GCC. It prepares and verifies a private import archive and its DLLs. The MSVC adapter uses the provider's libpq.lib. Keep the temporary provider independent of user data directories.

Use a temporary loopback-only PostgreSQL fixture. Keep all eight lane receipts, the install receipt and OS-specific dependency inspections. A failed run must retain its diagnostics. Use a fresh prefix for the next attempt. Existing installations are never replaced.

## Check the complete set locally

Pass four independent package directories and a new output path. Keep the private marker and the platform receipts. The nine files in attachments include one combined eight-line SHA256SUMS. The Unix host also invokes the local mirror verifier. A successful file audit cannot certify runtime behavior.

```sh
python3 -IB scripts/distribution/assemble.py "$OUT" "$MAC" "$LINUX" "$MSVC" "$GNU" --version 0.0.22 --commit "$PIN"
python3 -IB -m unittest discover -s scripts/distribution -p 'test_*.py'
```

Publish only with separate approval, a fresh version identity and repeated checks on the resulting archives. The website and mirror require the final public asset names, sizes and hashes. Keep the previous release available for rollback.
