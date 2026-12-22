#!/usr/bin/env python3
"""Generate reviewable download candidates outside the website. Never deploy."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import sys
import tempfile

HERE = Path(__file__).resolve().parent
WEB = HERE.parents[1]
# The stable website and compiler release tools are separate checkouts.
# Pin the reviewed validator. Do not execute an arbitrary local Python file.
VALIDATOR = "00f8cc3e46383c00635c71284868fbb55753ac73928b82938bd377311a726278"
ORIGINAL_COMMIT = "249dbaac7c057cfd22ebf2f9b23f6e9681d44592"
ORIGINAL_SUMS = "672ddb3bb7b45ba076da95a6814e1bab89192dfbe126182e7fe206ff2655d2f3"
ORIGINAL_CATALOG = "cf3c63d6b9055420cdc2b87e104f588c52ba759c502a8769b4b47c2ce78cfc00"


def require(ok, error):
    if not ok:
        raise ValueError(error)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def validator(path):
    # Compile only the bytes checked above, without consulting another tree's pyc.
    require(path.name == "ku_mirror.py" and path.is_file() and not path.is_symlink(),
            "expected the release tool scripts/ku_mirror.py")
    data = path.read_bytes()
    require(sha(data) == VALIDATOR, "unreviewed release tool revision")
    module = importlib.util.module_from_spec(importlib.util.spec_from_file_location("ku_mirror", path))
    exec(compile(data, str(path), "exec"), vars(module))
    return module


def names_for(sync, version, files):
    packages = sync.archives(version, files)
    expected = set(packages.values()) | {"SHA256SUMS"}
    expected.update(f + ".manifest.json" for f in packages.values())
    require(set(files) in (expected, expected | {"ku-language-" + version + ".vsix"}),
            "unexpected previous catalog entry")
    require(all(type(size) is int and 0 < size <= 512 * 1024**2 for size in files.values()),
            "invalid published size")
    return packages


def read_catalog(sync, source):
    # Accept data literals only. In particular never eval a Worker as a build script.
    records = list(re.finditer(r"(?ms)^const catalog = (\{.*?^\});$", source))
    require(len(records) == 1, "expected a single catalog declaration")
    original = records[0].group(1)
    require(re.fullmatch(r'''[\s\w.{}'":,-]+''', original, re.ASCII), "unexpected catalog syntax")
    catalog = json.loads(original.replace("'", '"'), object_pairs_hook=sync.unique)
    for tag, files in catalog.items():
        require(re.fullmatch("v" + sync.VERSION, tag) and isinstance(files, dict), "invalid release tag")
        names_for(sync, tag[1:], files)
    first = json.dumps(catalog.get("v0.0.21"), sort_keys=True, separators=(",", ":")).encode()
    require(sha(first) == ORIGINAL_CATALOG, "original v0.0.21 changed or missing")
    return catalog, records[0].span(1)


# The first transition needs to serve old HTML until the static deploy finishes.
# Only match the actual tag and filename from a GitHub release link.
HOOK = """  const prefix = gh+'download/';
  let matched = null;
  const page = new HTMLRewriter()
    .on('a[href]', {element(a) {
      const href = a.getAttribute('href');
      if (!href.startsWith(prefix)) return;
      const [tag, name, ...extra] = href.slice(prefix.length).split('/');
      if (extra.length || !Object.hasOwn(catalog,tag) || !Object.hasOwn(catalog[tag],name)) return;
      matched = tag;
      a.setAttribute('href', host+'download/'+tag+'/'+name);
    }})
    .on('div.not-content > details > summary', {element(s) {
      if (!matched) return;
      const release = matched;
      matched = null;
"""


def append(sync, source, tag, sizes, commit, checksum):
    catalog, (start, end) = read_catalog(sync, source)
    highest = max(tuple(map(int, v[1:].split("."))) for v in catalog)
    require(tuple(map(int, tag[1:].split("."))) >= highest, "refusing a catalog downgrade")
    stamp = "// Ku release " + tag + " " + commit + " " + checksum
    if tag in catalog:
        require(catalog[tag] == sizes, "refusing to replace a published catalog")
        require(tag == "v0.0.21" or stamp in source.splitlines(), "release digest or commit differs")
        return source
    if HOOK not in source:
        require(sha(source.encode()) == "3d15fc10318d203611099a2e4e410a2f33ddfe138033077162f1e0896b471687",
                "bridge changed, review how to handle mixed install pages")
        begin = source.index("  const release = 'v0.0.21';")
        source = source[:begin] + HOOK + source[source.index("      const label", begin):]
    entry = json.dumps({tag: sizes}, indent=2, sort_keys=True)[2:-2]
    worker = source[:end-1].rstrip() + ",\n" + entry + "\n}" + source[end:]
    require(read_catalog(sync, worker)[0] == {**catalog, tag: sizes}, "catalog did not round-trip")
    return worker.rstrip() + "\n" + stamp + "\n"


def component_for(source, version, packages):
    require('${project.website}download/${project.releaseTag}' in source
            and 'ku-${project.releasedVersion}-${suffix}' in source
            and source.count("data-ku-sources") == 1, "unexpected download component")
    for system, archive in packages.items():
        ext = r"zip" if system.startswith("windows-") else r"tar\.(?:xz|gz)"
        pattern = "'" + system + r"\." + ext + "'"
        suffix = archive[len("ku-" + version + "-"):]
        source, count = re.subn(pattern, "'" + suffix + "'", source)
        require(count == 1, "missing or repeated download target")
    return source


def prepare(sync, version, commit, metadata, assets, web=WEB):
    sync.identity(version, commit)
    release, tag = sync.snapshot(version, metadata)
    records = sync.release_assets(version, commit, release, tag)
    sync.verify(assets, version, commit, records, exact=False)
    sizes = {n: a[0] for n, a in records.items()}
    packages = names_for(sync, version, sizes)
    if version == "0.0.21":
        require(commit == ORIGINAL_COMMIT and records["SHA256SUMS"][1] == ORIGINAL_SUMS,
                "v0.0.21 must match its verified release")
    old_worker = sync.read(web / "deploy/download/worker.mjs")
    old_component = sync.read(web / "src/components/Downloads.astro")
    versions = sync.read(web / "src/data/versions.json")
    active = sync.decode(versions)
    ref = "v" + version
    require(active["releaseTag"] == "v" + active["released"]
            and active["releaseUrl"] == sync.GITHUB + "/tag/" + active["releaseTag"],
            "inconsistent website version metadata")
    require(active["releaseTag"] in read_catalog(sync, old_worker.decode())[0] or active["releaseTag"] == ref,
            "current website has no matching catalog")
    if active["releaseTag"] == ref:
        require(active["releaseCommit"] == commit, "website release commit mismatch")
    files = {
        "previous/worker.mjs": old_worker,
        "previous/Downloads.astro": old_component,
        "previous/versions.json": versions,
        "candidate/worker.mjs": append(sync, old_worker.decode(), ref, sizes, commit, records["SHA256SUMS"][1]).encode(),
        "candidate/Downloads.astro": component_for(old_component.decode(), version, packages).encode(),
    }
    receipt = {
        "state": "offline-only", "tag": ref, "commit": commit, "release": release["html_url"],
        "release_id": release["id"], "published_at": release["published_at"],
        "files": {k: sha(v) for k, v in files.items()},
        "current_site_tag": active["releaseTag"],
        "requires_separate_site_release": active["releaseTag"] != ref,
        "assets": {n: {"size": val[0], "sha256": val[1]} for n, val in records.items()},
    }
    files["receipt.json"] = (json.dumps(receipt, sort_keys=True, indent=2) + "\n").encode()
    return files


def save(files, output):
    parent = output.parent.resolve(strict=True)
    require(parent != WEB.parent and WEB.parent not in parent.parents,
            "use an external staging area, outside the worktree")
    require(output.name not in ("", ".", "..") and not os.path.lexists(output), "output must be new")
    with tempfile.TemporaryDirectory(prefix=".ku-download-", dir=str(parent)) as temporary:
        payload = Path(temporary) / "release"
        payload.mkdir(mode=0o700)
        for name, data in files.items():
            dst = payload / name
            dst.parent.mkdir(exist_ok=True)
            dst.write_bytes(data)
        require(not os.path.lexists(output), "output already exists")
        payload.rename(output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("commit")
    parser.add_argument("--release-tool", type=Path, default=WEB.parent / "scripts/ku_mirror.py")
    parser.add_argument("--metadata", type=Path, required=True)
    parser.add_argument("--assets", type=Path, required=True)
    parser.add_argument("--output", type=Path, help="new external directory, omit for preview")
    args = parser.parse_args()
    files = prepare(validator(args.release_tool), args.version, args.commit, args.metadata, args.assets)
    if args.output:
        save(files, args.output)
    print(files["receipt.json"].decode(), end="")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as exc:
        sys.exit("download candidate refused: " + str(exc))
