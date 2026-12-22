#!/bin/sh
# Explicit, optional builds only. Legacy block and get retain build.sh.
set -eu
umask 077
if [ "$#" -lt 4 ] || [ "$#" -gt 6 ]; then
    echo 'usage: sh build_service.sh /path/ku-stage5 /path/clang /new/build async|service [/path/stage5 [project-sha256]]' >&2
    exit 2
fi
case "$4" in async|service) ;; *) exit 2 ;; esac
for p in "$1" "$2" "$3"; do
    case "$p" in /*) ;; *) echo 'absolute paths required' >&2; exit 2 ;; esac
done
test -x "$1" && test -x "$2" || exit 2
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd -P)
stage=${5-"$(CDPATH= cd -- "$here/.." && pwd -P)"}
case "$stage" in /*) ;; *) exit 2 ;; esac
mkdir "$3"
if [ "$#" -eq 6 ]; then
    python3 -B "$here/prepare.py" --profile "$4" --out "$3/project" --stage5 "$stage" --seal "$6"
else
    python3 -B "$here/prepare.py" --profile "$4" --out "$3/project" --stage5 "$stage"
fi
cd "$3/project"
exec "$1" build src/main.ku --root . --cc "$2" -o "$3/$4-emit"
