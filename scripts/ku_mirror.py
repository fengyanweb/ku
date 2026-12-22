#!/usr/bin/env python3
"""Publish a verified Ku GitHub release on the dedicated static mirror (Python 3.6+)."""
import argparse
import contextlib
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request


API = "https://api.github.com/repos/fengyanweb/ku"
GITHUB = "https://github.com/fengyanweb/ku/releases"
PUBLIC = Path("/www/wwwroot/kudl.baiduc.fun")
PRIVATE = Path("/www/backup/kudl-release")
TARGETS = {
    "macos-arm64": "aarch64-apple-darwin",
    "linux-x64-gnu": "x86_64-unknown-linux-gnu",
    "windows-x64-msvc": "x86_64-pc-windows-msvc",
    "windows-x64-gnu": "x86_64-pc-windows-gnu",
}
VERSION = r"(?:0|[1-9][0-9]{0,5})(?:\.(?:0|[1-9][0-9]{0,5})){2}"
META_LIMIT = 4 * 1024 * 1024
CHUNK = 64 * 1024


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def identity(version, commit):
    require(re.fullmatch(VERSION, version) and re.fullmatch("[0-9a-f]{40}", commit),
            "expected a stable version and full source commit")


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "duplicate JSON property")
        result[key] = value
    return result


def decode(data):
    require(len(data) <= META_LIMIT, "metadata too large")
    return json.loads(data.decode("utf-8-sig"), object_pairs_hook=unique)


def regular(path):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode), "not a regular file: " + str(path))
    return info


def read(path):
    require(regular(path).st_size <= META_LIMIT, "metadata too large: " + path.name)
    return path.read_bytes()


def checked(path, asset):
    size, digest = asset
    require(regular(path).st_size == size, "length mismatch: " + path.name)
    sha = hashlib.sha256()
    with path.open("rb") as f:
        for data in iter(lambda: f.read(CHUNK), b""):
            sha.update(data)
    require(sha.hexdigest() == digest, "SHA-256 mismatch: " + path.name)


def archives(version, assets):
    names = {}
    for system in TARGETS:
        suffixes = [".zip"] if system.startswith("windows") else [".tar.gz", ".tar.xz"]
        choices = {"ku-" + version + "-" + system + s for s in suffixes}.intersection(assets)
        require(len(choices) == 1, "missing or ambiguous target: " + system)
        names[system] = choices.pop()
    return names


def release_assets(version, commit, release, tag):
    identity(version, commit)
    ref = "v" + version
    require(release["html_url"] == GITHUB + "/tag/" + ref and release["tag_name"] == ref
            and release["draft"] is False and release["prerelease"] is False
            and release["published_at"] and release["url"] == API + "/releases/" + str(release["id"]),
            "not a public stable Ku release")
    require(tag["ref"] == "refs/tags/" + ref and tag["url"] == API + "/git/refs/tags/" + ref
            and tag["object"]["type"] == "commit" and tag["object"]["sha"] == commit
            and tag["object"]["url"] == API + "/git/commits/" + commit,
            "expected a lightweight release tag on the pinned commit")
    target = release["target_commitish"]
    if re.fullmatch("[a-fA-F0-9]{40}", target):
        require(target.lower() == commit, "release commit disagrees with the tag")
    assets = {}
    for asset in release["assets"]:
        name = asset["name"]
        require(name not in assets and asset["state"] == "uploaded"
                and asset["browser_download_url"] == GITHUB + "/download/" + ref + "/" + name
                and type(asset["size"]) is int and 0 < asset["size"] <= 512 * 1024 * 1024
                and re.fullmatch("sha256:[0-9a-f]{64}", asset["digest"]),
                "invalid, duplicated or incomplete GitHub asset")
        assets[name] = (asset["size"], asset["digest"][7:])
    bundles = set(archives(version, assets).values())
    expected = bundles.union(name + ".manifest.json" for name in bundles) | {"SHA256SUMS"}
    optional = "ku-language-" + version + ".vsix"
    require(set(assets) in (expected, expected | {optional}), "unexpected or missing release attachments")
    return assets


def verify(directory, version, commit, assets, exact=True):
    if exact:
        require({p.name for p in directory.iterdir()} == set(assets), "unexpected files or incomplete version")
    for name, asset in assets.items():
        checked(directory / name, asset)
    sums = {}
    for line in read(directory / "SHA256SUMS").decode("ascii").splitlines():
        digest, sep, name = line.partition("  ")
        require(sep and name not in sums, "invalid or duplicate checksum")
        sums[name] = digest
    require(sums == {n: a[1] for n, a in assets.items() if n != "SHA256SUMS"},
            "SHA256SUMS does not match the exact GitHub asset set")
    for system, name in archives(version, assets).items():
        manifest = decode(read(directory / (name + ".manifest.json")))
        files = manifest["files"]
        cli = "ku.exe" if system.startswith("windows") else "ku"
        require(manifest["format"] == "ku-full-sdk-distribution-v1"
                and manifest["version"] == version and manifest["source_commit"] == commit
                and manifest["target"] == TARGETS[system] and manifest["archive"] == name
                and (manifest["size"], manifest["sha256"]) == assets[name]
                and manifest["entry_count"] == len(files)
                and files[cli]["sha256"] == manifest["cli_sha256"]
                and files["libku.rlib"]["sha256"] == manifest["sdk_library_sha256"]
                and all(re.fullmatch("[0-9a-f]{64}", manifest[k])
                        for k in ("bundle_id", "cli_sha256", "sdk_library_sha256")),
                "SDK manifest mismatch: " + name)


def index(version, assets):
    names = archives(version, assets)
    base = "/ku/releases/v" + version + "/"
    rows = "".join('<tr><td>{}</td><td><a href="{}{}">{}</a></td></tr>'.format(
        label, base, names[key], names[key]) for label, key in
        (("macOS", "macos-arm64"), ("Linux", "linux-x64-gnu"), ("Windows", "windows-x64-msvc")))
    page = (
        '<!doctype html><html lang="zh-CN"><meta charset="utf-8">'
        '<meta name="viewport" content="width=device-width,initial-scale=1"><title>Ku 编程语言 · 下载</title>'
        '<style>body{font:17px/1.65 system-ui,sans-serif;color:#36363f;background:#f7f8f2;'
        'max-width:48rem;margin:8vh auto;padding:0 1rem}a{color:#506f30;text-underline-offset:.15em}'
        'table{width:100%;border-collapse:collapse;text-align:left}td,th{padding:.6rem 0;'
        'border-bottom:1px solid #c0c3ce;overflow-wrap:anywhere}td:first-child{width:26%}'
        'summary{cursor:pointer}details,p{margin:1rem 0}a{overflow-wrap:anywhere}'
        '@media(prefers-color-scheme:dark){body{background:#191b1c;color:#eee}a{color:#badb8a}}</style>'
        '<main><h1>Ku 编程语言</h1><p>稳定版 ' + version + '</p><table><thead><tr><th>平台</th>'
        '<th>下载</th></tr></thead><tbody>' + rows + '</tbody></table><details>'
        '<summary>其他下载与文件校验</summary><a href="' + base + names["windows-x64-gnu"] +
        '">Windows x64 GNU / MinGW-w64</a> · <a href="' + base + 'SHA256SUMS">SHA256SUMS</a>'
        '</details><p><a href="https://ku-lang.com/">返回官网</a> · '
        '<a href="https://beian.miit.gov.cn/">湘ICP备2026022371号-1</a></p></main></html>\n')
    return page.encode("utf-8")


class AssetRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        url = urllib.parse.urlsplit(newurl)
        require(urllib.parse.urlsplit(req.full_url).netloc == "github.com" and url.scheme == "https"
                and url.netloc in {"release-assets.githubusercontent.com", "objects.githubusercontent.com",
                                   "github-releases.githubusercontent.com"}, "unexpected GitHub redirect")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def request(url, offset=0):
    headers = {"User-Agent": "ku-official-mirror", "Accept-Encoding": "identity"}
    if offset:
        headers["Range"] = "bytes={}-".format(offset)
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), AssetRedirect())
    return opener.open(urllib.request.Request(url, headers=headers), timeout=20)


def snapshot(version, folder=None, historical=False):
    def document(filename, route):
        if folder is not None:
            return decode(read(folder / filename))
        with request(API + route) as response:
            require(response.getcode() == 200, "GitHub metadata unavailable")
            return decode(response.read(META_LIMIT + 1))
    route = "/releases/tags/v" + version if historical else "/releases/latest"
    return [document("github-latest.json", route),
            document("gh-tag.json", "/git/ref/tags/v" + version)]


def download(version, name, asset, part):
    size = asset[0]
    start = regular(part).st_size if os.path.lexists(part) else 0
    require(start <= size, "oversized partial file")
    if start == size:
        return
    url = GITHUB + "/download/v" + version + "/" + name
    with request(url, start) as response:
        require(response.getcode() == (206 if start else 200), "unexpected download status")
        if start:
            require(response.headers.get("Content-Range") == "bytes {}-{}/{}".format(start, size-1, size),
                    "incorrect resume range")
        require(response.headers.get("Content-Length") == str(size - start)
                and response.headers.get("Content-Encoding", "identity") == "identity",
                "incorrect response size or encoding")
        now = time.monotonic()
        with part.open("ab" if os.path.lexists(part) else "xb") as out:
            left = size - start
            while left:
                data = response.read(min(CHUNK, left))
                require(data and len(data) <= left, "download interrupted, retry sync")
                out.write(data)
                left -= len(data)
                elapsed = time.monotonic() - now
                require(elapsed < 5400, "download duration limit")
                pause = (size - start - left) / 131072.0 - elapsed
                if pause > 0:
                    time.sleep(pause)
            out.flush()
            os.fsync(out.fileno())


def plain_dir(path, create=False, private=False):
    if create and not os.path.lexists(path):
        path.mkdir(mode=0o700)
        path.chmod(0o700 if private else 0o755)
    require(path.resolve() == path and path.is_dir(), "expected a plain directory: " + str(path))
    if private:
        info = path.stat()
        require(info.st_uid == os.geteuid() and not (info.st_mode & 0o077),
                "private storage must belong to this account with mode 0700")
    return path


def save(path, data, mode=0o600):
    # Create the complete file outside the document root, on the same filesystem.
    fd, name = tempfile.mkstemp(dir=str(PRIVATE))
    try:
        with os.fdopen(fd, "wb") as f:
            f.write(data)
            os.fchmod(f.fileno(), mode)
            f.flush()
            os.fsync(f.fileno())
        os.replace(name, str(path))
    finally:
        if os.path.lexists(name):
            os.unlink(name)


@contextlib.contextmanager
def exclusive():
    plain_dir(PUBLIC)
    plain_dir(PRIVATE, private=True)
    require(PUBLIC.stat().st_dev == PRIVATE.stat().st_dev, "staging and site must share a filesystem")
    fd = os.open(str(PRIVATE / "sync.lock"), os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "r+b") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


def prepare(version, commit, assets, stage, fetch, apply):
    tag = "v" + version
    inbox = PRIVATE / "inbox" / tag
    if os.path.lexists(inbox):
        plain_dir(inbox)
    if apply or os.path.lexists(stage):
        plain_dir(stage, create=apply)
    actions = {}
    for name, asset in sorted(assets.items()):
        target = stage / name
        source = inbox / name
        if os.path.lexists(target):
            regular(target)
            try:
                checked(target, asset)
            except ValueError:
                pass  # Replace corrupt private staging only after verifying a fresh copy.
            else:
                actions[name] = "reuse"
                continue
        if os.path.lexists(source):
            checked(source, asset)
            actions[name] = "local"
        else:
            actions[name] = "fetch"
    print(json.dumps(actions, sort_keys=True), flush=True)
    if not apply:
        return
    require(fetch or "fetch" not in actions.values(), "missing verified uploads, provide inbox files or request --fetch")
    parts = plain_dir(PRIVATE / (tag + ".parts"), True, True)
    needed = sum(assets[n][0] for n in assets if actions[n] != "reuse")
    require(shutil.disk_usage(PRIVATE).free >= needed + 64 * 1024 ** 2, "insufficient staging space")
    for name, action in sorted(actions.items()):
        if action == "reuse":
            continue
        part = parts / (name + ".part")
        if action == "local":
            # A completed local file supersedes network progress, never the public copy.
            if os.path.lexists(part):
                regular(part)
                part.unlink()
            with (inbox / name).open("rb") as src, part.open("xb") as dest:
                shutil.copyfileobj(src, dest, CHUNK)
                dest.flush()
                os.fsync(dest.fileno())
        else:
            download(version, name, assets[name], part)
        try:
            checked(part, assets[name])
        except ValueError:
            # Only remove corrupt temporary data created by this sync job.
            part.unlink()
            raise
        part.chmod(0o644)
        os.rename(str(part), str(stage / name))
    verify(stage, version, commit, assets)


def current(home):
    if not os.path.lexists(home):
        return None
    data = read(home)
    match = re.search(r"<p>稳定版 (" + VERSION + r")</p>", data.decode("utf-8"))
    require(match, "unmanaged site index, refusing to replace it")
    previous = match.group(1)
    # Historical managed pages only. Do not turn an arbitrary site into a mirror.
    prefix = 'href="/ku/releases/v' + re.escape(previous) + '/'
    filenames = set(re.findall(prefix + r'([^"/]+)"', data.decode("utf-8")))
    require(data == index(previous, filenames), "unmanaged index")
    return previous


def publish(version, commit, apply=False, fetch=False, rollback=False):
    identity(version, commit)
    tag = "v" + version
    with exclusive():
        home = PUBLIC / "index.html"
        old = current(home)
        receipt = PRIVATE / (tag + ".approved.json")
        records = decode(read(receipt)) if rollback else snapshot(version)
        assets = release_assets(version, commit, *records)
        if os.path.lexists(receipt):
            require(release_assets(version, commit, *decode(read(receipt))) == assets,
                    "release conflicts with a previous activation")
        if old and version != old:
            newer = tuple(map(int, version.split("."))) > tuple(map(int, old.split(".")))
            require(newer != rollback, "use rollback to return to an earlier approved release")
            prior = PRIVATE / ("v" + old + ".approved.json")
            if not rollback:
                # Ensure the previous site can actually be restored, including
                # after a first manual deployment with no local receipt.
                known = os.path.lexists(prior)
                previous = decode(read(prior)) if known else snapshot(old, historical=True)
                old_commit = previous[1]["object"]["sha"]
                old_assets = release_assets(old, old_commit, *previous)
                verify(plain_dir(PUBLIC / "ku" / "releases" / ("v" + old)), old, old_commit, old_assets)
                if apply and not known:
                    save(prior, json.dumps(previous, sort_keys=True).encode("utf-8"))
        releases = PUBLIC / "ku" / "releases"
        for folder in (releases.parent, releases):
            if os.path.lexists(folder):
                plain_dir(folder)
        final = releases / tag
        stage = PRIVATE / (tag + ".stage")
        exists = os.path.lexists(final)
        if exists:
            verify(plain_dir(final), version, commit, assets)
            print("already complete", tag)
        else:
            require(not rollback, "historical public directory missing")
            prepare(version, commit, assets, stage, fetch, apply)
        print("current", old, "requested", tag, commit, flush=True)
        if not apply:
            return
        if not rollback:
            require(release_assets(version, commit, *snapshot(version)) == assets,
                    "GitHub release changed before activation")
        require(current(home) == old, "site changed during sync")
        if old and old != version:
            backup = PRIVATE / ("v" + old + ".index.html")
            save(backup, read(home))
        if not exists:
            plain_dir(releases.parent, True)
            plain_dir(releases, True)
            require(releases.stat().st_dev == stage.stat().st_dev, "cross-device activation")
            require(not os.path.lexists(final), "new version already appeared")
            stage.chmod(0o755)
            os.rename(str(stage), str(final))
        if not os.path.lexists(receipt):
            save(receipt, json.dumps(records, sort_keys=True).encode("utf-8"))
        if old != version:
            save(home, index(version, assets), 0o644)
        print("active", tag)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command")
    for name in ("plan", "sync", "rollback"):
        cmd = commands.add_parser(name)
        cmd.add_argument("version", help="stable version without v")
        cmd.add_argument("commit", help="approved 40-character source SHA")
        if name == "plan":
            cmd.add_argument("--metadata", type=Path, required=True)
            cmd.add_argument("--assets", type=Path, required=True)
        else:
            cmd.add_argument("--apply", action="store_true", help="default is preview")
        if name == "sync":
            cmd.add_argument("--fetch", action="store_true", help="fill missing uploads from the public release")
    args = parser.parse_args()
    if not args.command:
        parser.error("choose plan, sync or rollback")
    identity(args.version, args.commit)
    if args.command == "plan":
        assets = release_assets(args.version, args.commit, *snapshot(args.version, args.metadata))
        verify(args.assets, args.version, args.commit, assets, exact=False)
        for name, (size, digest) in sorted(assets.items()):
            print(digest, size, name)
        print("offline plan only", len(assets), "files", sum(a[0] for a in assets.values()), "bytes")
    else:
        publish(args.version, args.commit, args.apply, getattr(args, "fetch", False), args.command == "rollback")


if __name__ == "__main__":
    try:
        main()
    except urllib.error.HTTPError as exc:
        sys.exit("GitHub request failed, HTTP " + str(exc.code))
    except urllib.error.URLError:
        sys.exit("GitHub request failed")
    except (OSError, ValueError, TypeError, KeyError, AttributeError) as exc:
        sys.exit("mirror stopped: " + str(exc))
