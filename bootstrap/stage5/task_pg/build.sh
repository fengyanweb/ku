#!/bin/sh
# Staging a compiler component is separate from compiling a user project.
# No environment fallback to daily ku. The generator is built with Ku itself.
set -eu
umask 077
test "$#" = 3 || test "$#" = 4 || { echo 'usage: build.sh /path/to/ku-stage5 /path/to/clang /new/build/dir [block|get]' >&2; exit 2; }
case "${4-block}" in block|get) part=${4-block};; *) exit 2;; esac
for p in "$1" "$2" "$3"; do case "$p" in /*) ;; *) echo 'absolute paths required' >&2; exit 2;; esac; done
test -x "$1" && test -x "$2" || exit 2
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd -P)
mkdir "$3"
mkdir "$3/project" "$3/project/src"
cd "$3/project"
for file in ku.mod ku.lock src/common.ku src/host.c src/host.h src/host.ku \
    src/ku.interop src/numeric.ku src/products_read.ku src/products_types.ku src/sha256.c; do
    cp "$here/../driver/$file" "$file"
done
for file in "$here"/src/*.ku; do
    case "$file" in
        */main.ku) test "$part" = block || continue ;;
        */get_*.ku|*/pg_get.ku) test "$part" = block && continue ;;
    esac
    test ! -e "src/$(basename "$file")" && test ! -L "$file" || exit 2
    cp "$file" src/
done
if test "$part" != block; then cp "$here/entries/$part.ku" src/main.ku; fi
exec "$1" build src/main.ku --root . --cc "$2" -o "$3/$part-emit"
