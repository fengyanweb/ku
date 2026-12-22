#!/bin/sh
# Reconstruct one generation of a sealed local Stage5 source kit.
# The kit is never an output. Compare executable bytes before accepting next/.
set -eu
umask 077
export LC_ALL=C PATH=/usr/bin:/bin
die() { printf '%s\n' "$*" >&2; exit 1; }
[ "$#" = 3 ] || die "usage: sh rebuild-family.sh KIT NEW_OUTPUT SHA256_OF_KIT_MANIFEST"
src=$(cd "$1" && pwd -P)
seal=$3
case "$seal" in *[!0-9a-f]*|'') die 'invalid SHA-256';; esac
[ "${#seal}" -eq 64 ] || die 'invalid SHA-256'
case "$2" in /*) out=$2;; *) out=$PWD/$2;; esac
parent=$(cd "$(dirname "$out")" && pwd -P)
out=$parent/$(basename "$out")
case "$out/" in "$src/"*) die 'use an output outside the source kit';; esac

verify() (
    cd "$1"
    [ -f SHA256SUMS ] && [ ! -L SHA256SUMS ] || die 'missing kit manifest'
    printf '%s  SHA256SUMS\n' "$seal" | shasum -a 256 -c - >/dev/null
    # Only relative paths of known source files, never links or extra inputs.
    [ -d stage5 ] && [ -d projects ] || die 'incomplete kit'
    [ -z "$(find stage5 projects ! -type d ! -type f -print)" ] || die 'nonregular input'
    awk 'NF!=2 || length($1)!=64 || $1 !~ /^[a-f0-9]+$/ ||
         $2 !~ /^(stage5|projects)\/[a-zA-Z0-9.+_\/-]+$/ ||
         $2 ~ /(^|\/)\.\.?($|\/)/ || $2 ~ /\/\// || seen[$2]++ {exit 1}
         END {if (!NR) exit 1}' SHA256SUMS || die 'invalid or duplicate input'
    [ "$(find stage5 projects -type f -print | wc -l)" -eq "$(wc -l < SHA256SUMS)" ] || die 'unexpected file'
    shasum -a 256 -c SHA256SUMS >/dev/null
    for tool in bin/ku-bootstrap bin/ku-graph bin/ku-flow bin/ku-stage5 \
      bootstrap/stage5/runtime/task-http/generator bootstrap/stage5/runtime/task-pg/generator; do
        [ -x "stage5/$tool" ] || die "non-executable $tool"
    done
)
verify "$src"
mkdir "$out" || die 'need a new output directory'
mkdir "$out/work" "$out/tools" "$out/home" "$out/tmp" "$out/draft"
for name in clang ld as xcrun; do
    [ -x "/usr/bin/$name" ] || die "missing C tool $name"
    ln -s "/usr/bin/$name" "$out/tools/$name"
done
app=$src/stage5
new=$out/draft/stage5
consumer=$out/work/seed
share=bootstrap/stage5
cp "$src/SHA256SUMS" "$out/draft/"
# Never inherit a target executable. The working compiler only receives
# the four tools it needs to build the two service emitters from source.
while read -r digest name; do
    case "$name" in
        stage5/bin/ku-stage5|stage5/bin/ku-graph|stage5/bin/ku-bootstrap|stage5/bin/ku-flow|stage5/"$share"/runtime/task-*/generator) continue;;
    esac
    dir=$out/draft/${name%/*}
    [ -d "$dir" ] || mkdir -p "$dir"
    cp "$src/$name" "$out/draft/$name"
done < "$src/SHA256SUMS"
mkdir -p "$consumer/$share/runtime"
cp -R "$app/bin" "$consumer/"
cp -R "$app/$share/core" "$consumer/$share/"
for name in "$app/$share/runtime/"*; do
    case "${name##*/}" in task-http|task-pg) continue;; esac
    cp -R "$name" "$consumer/$share/runtime/"
done
launch() (
    cd "$1"
    exe=$2
    shift 2
    exec /usr/bin/env -i LC_ALL=C PATH="$out/tools" HOME="$out/home" TMPDIR="$out/tmp" \
        "$exe" "$@" </dev/null
)
compare() {
    cmp -s "$1" "$app/$2" || die "different output: $2"
    [ ! -e "$new/$2" ] && [ ! -L "$new/$2" ] || die "existing artifact: $2"
    mv "$1" "$new/$2"
    printf 'identical %s\n' "$2"
}
# Input/output relative placement affects generated application file roots.
# Build on copies; a source checkout must never acquire temporary outputs.
project() {
    copy=$out/work/$1
    mkdir "$copy"
    cp -R "$2" "$copy/$3"
    launch "$copy/$3" "$consumer/bin/ku-stage5" build "$4" --root . --cc /usr/bin/clang -o "$copy/$5"
    compare "$copy/$5" "$6"
}
project launcher "$app/$share/driver" project src/main.ku project/ku-stage5 bin/ku-stage5
project scanner "$src/projects/scanner" project src/bootstrap/stage5/graph.ku independent-graph bin/ku-graph
project http "$src/projects/http" consumer src/main.ku generator "$share/runtime/task-http/generator"
project pg "$src/projects/pg" project src/main.ku generator "$share/runtime/task-pg/generator"
launch "$out/work" "$app/bin/ku-stage5" build-flow --cc /usr/bin/clang -o "$out/work/ku-flow"
compare "$out/work/ku-flow" bin/ku-flow
launch "$out/work" "$app/bin/ku-stage5" build-core --cc /usr/bin/clang -o "$out/work/core"
compare "$out/work/core/ku-bootstrap" bin/ku-bootstrap
[ -z "$(find "$out/tmp" -mindepth 1 -print)" ] || die 'temporary build files leaked'
verify "$src"
verify "$out/draft"
mv "$out/draft" "$out/next"
printf 'verified %s\n' "$out/next"
