"""Offline mirror rehearsal. No network access or production paths."""
import contextlib
import copy
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock


spec = importlib.util.spec_from_file_location(
    "ku_mirror", str(Path(__file__).resolve().parents[2] / "scripts" / "ku_mirror.py"))
mirror = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mirror)
COMMIT = "b" * 40
VERSION = "1.2.3"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def release(version=VERSION, compressed="tar.gz"):
    tag = "v" + version
    data = {}
    for key, target in mirror.TARGETS.items():
        win = key.startswith("windows")
        name = "ku-{}-{}.{}".format(version, key, "zip" if win else compressed)
        blob = name.encode() + b"x" * (mirror.CHUNK + 64)
        data[name] = blob
        data[name + ".manifest.json"] = json.dumps({
            "format": "ku-full-sdk-distribution-v1", "version": version, "source_commit": COMMIT,
            "target": target, "archive": name, "size": len(blob), "sha256": sha(blob),
            "bundle_id": "c" * 64, "entry_count": 2, "cli_sha256": "a" * 64,
            "sdk_library_sha256": "b" * 64, "files": {
                "ku.exe" if win else "ku": {"sha256": "a" * 64},
                "libku.rlib": {"sha256": "b" * 64}}}).encode()
    data["ku-language-" + version + ".vsix"] = b"stable-only"
    data["SHA256SUMS"] = "".join(sha(b) + "  " + n + "\n" for n, b in sorted(data.items())).encode()
    rec = {"url": mirror.API + "/releases/12", "id": 12, "target_commitish": COMMIT,
           "tag_name": tag, "html_url": mirror.GITHUB + "/tag/" + tag,
           "published_at": "2027-03-01T00:00:00Z", "draft": False, "prerelease": False,
           "assets": [{"state": "uploaded", "name": n, "size": len(b), "digest": "sha256:" + sha(b),
                       "browser_download_url": mirror.GITHUB + "/download/" + tag + "/" + n}
                      for n, b in data.items()]}
    ref = {"ref": "refs/tags/" + tag, "url": mirror.API + "/git/refs/tags/" + tag,
           "object": {"type": "commit", "sha": COMMIT, "url": mirror.API + "/git/commits/" + COMMIT}}
    return data, [rec, ref]


class Reply(io.BytesIO):
    def __init__(self, data, start=0):
        super().__init__(data[start:])
        self.code = 206 if start else 200
        self.headers = {"Content-Length": str(len(data)-start),
                        "Content-Range": "bytes {}-{}/{}".format(start, len(data)-1, len(data))}

    def getcode(self):
        return self.code


class MirrorTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        base = Path(temp.name).resolve()
        self.public, self.private = base / "site", base / "private"
        self.public.mkdir()
        self.private.mkdir(0o700)
        self.home = self.public / "index.html"
        self.final = self.public / "ku" / "releases" / ("v" + VERSION)
        self.data, self.records = release()
        self.calls = []
        self.log = io.StringIO()
        self.stack = contextlib.ExitStack()
        self.addCleanup(self.stack.close)
        self.stack.enter_context(contextlib.redirect_stdout(self.log))
        for name, value in (("PUBLIC", self.public), ("PRIVATE", self.private), ("request", self.request)):
            self.stack.enter_context(mock.patch.object(mirror, name, value))
        self.stack.enter_context(mock.patch.object(mirror.time, "sleep"))
        self.stack.enter_context(mock.patch("urllib.request.OpenerDirector.open",
                                            side_effect=AssertionError("network forbidden")))

    def request(self, url, offset=0):
        if url == mirror.API + "/releases/latest":
            return Reply(json.dumps(self.records[0]).encode())
        if url == mirror.API + "/git/ref/tags/" + self.records[0]["tag_name"]:
            return Reply(json.dumps(self.records[1]).encode())
        name = url.rsplit("/", 1)[-1]
        self.assertEqual(url, mirror.GITHUB + "/download/" + self.records[0]["tag_name"] + "/" + name)
        self.calls.append((name, offset))
        return Reply(self.data[name], offset)

    def upload(self, version=VERSION):
        inbox = self.private / "inbox" / ("v" + version)
        inbox.mkdir(parents=True)
        for name, body in self.data.items():
            (inbox / name).write_bytes(body)
        return inbox

    def test_preview_then_reuse_uploaded_files(self):
        self.upload()
        mirror.publish(VERSION, COMMIT)
        self.assertFalse(self.home.exists())
        self.assertFalse(self.final.exists())
        mask = os.umask(0o077)
        try:
            mirror.publish(VERSION, COMMIT, True)
        finally:
            os.umask(mask)
        self.assertEqual(self.final.parent.stat().st_mode & 0o777, 0o755)
        self.assertEqual(self.home.stat().st_mode & 0o777, 0o644)
        self.assertEqual({p.name: p.read_bytes() for p in self.final.iterdir()}, self.data)
        old = self.home.stat()
        mirror.publish(VERSION, COMMIT, True, True)
        self.assertEqual(old.st_ino, self.home.stat().st_ino)
        self.assertEqual([], self.calls)
        page = self.home.read_text()
        self.assertEqual(page.split("<tbody>")[1].split("</tbody>")[0].count("<tr>"), 3)
        self.assertIn("windows-x64-gnu", page.split("<details>")[1])
        self.assertNotIn("github.com", page)

    def test_source_validation(self):
        for key, bad in (("draft", True), ("target_commitish", "c" * 40), ("prerelease", True), ("published_at", None),
                         ("tag_name", "v1.2.3-dev"), ("html_url", "https://example.org/")):
            with self.assertRaises(ValueError):
                mirror.release_assets(VERSION, COMMIT, dict(self.records[0], **{key: bad}), self.records[1])
        for key, bad in (("browser_download_url", "https://example.org/"), ("state", "new"),
                         ("name", "../dev.vsix"), ("digest", None), ("size", 0)):
            rec, tag = copy.deepcopy(self.records)
            rec["assets"][0][key] = bad
            with self.assertRaises((TypeError, ValueError)):
                mirror.release_assets(VERSION, COMMIT, rec, tag)
        for version in ["v1.2.3", "../1.2.3", "1.2.3-dev", "01.2.3"]:
            with self.assertRaises(ValueError):
                mirror.publish(version, COMMIT, True)
        with self.assertRaises(ValueError):
            mirror.publish(VERSION, "a" * 40, True)
        with self.assertRaises(ValueError):
            mirror.AssetRedirect().redirect_request(
                mirror.urllib.request.Request(mirror.GITHUB), None, 302, "", {}, "https://example.org/file")
        self.assertFalse(self.home.exists())

    def test_missing_or_mutated_upload(self):
        inbox = self.upload()
        (inbox / "SHA256SUMS").unlink()
        with self.assertRaises(ValueError):
            mirror.publish(VERSION, COMMIT, True)
        (inbox / "SHA256SUMS").write_bytes(b"0" * len(self.data["SHA256SUMS"]))
        with self.assertRaises(ValueError):
            mirror.publish(VERSION, COMMIT, True, True)
        self.assertFalse(self.final.exists())
        self.assertEqual([], self.calls)

    def test_public_checksum_and_manifest_agreement(self):
        for name in ("SHA256SUMS", next(n for n in self.data if n.endswith(".json"))):
            with tempfile.TemporaryDirectory() as temp:
                folder = Path(temp)
                data = dict(self.data)
                data[name] = b"bad\n" if name == "SHA256SUMS" else data[name].replace(
                    COMMIT.encode(), b"f" * 40)
                if name != "SHA256SUMS":
                    data["SHA256SUMS"] = data["SHA256SUMS"].replace(
                        sha(self.data[name]).encode(), sha(data[name]).encode())
                for path, body in data.items():
                    (folder / path).write_bytes(body)
                assets = {key: (len(body), sha(body)) for key, body in data.items()}
                with self.assertRaisesRegex(ValueError, "checksum|manifest mismatch"):
                    mirror.verify(folder, VERSION, COMMIT, assets)

    def test_resume_only_missing_upload_after_interruption(self):
        inbox = self.upload()
        name = next(n for n in self.data if n.endswith(".zip"))
        (inbox / name).unlink()
        bad = Reply(self.data[name])
        bad.truncate(252)
        with mock.patch.object(mirror, "request", side_effect=lambda url, offset=0:
                               bad if url.endswith("/" + name) else self.request(url, offset)):
            with self.assertRaisesRegex(ValueError, "interrupted"):
                mirror.publish(VERSION, COMMIT, True, True)
        self.assertFalse(self.final.exists())
        self.assertFalse(self.home.exists())
        mirror.publish(VERSION, COMMIT, True, True)
        self.assertEqual(self.calls, [(name, 252)])
        self.assertEqual((self.final / name).read_bytes(), self.data[name])

    def test_resume_refuses_wrong_range(self):
        name = next(iter(self.data))
        part = self.private / "x.part"
        part.write_bytes(b"x")
        wrong = Reply(self.data[name], 1)
        wrong.headers["Content-Range"] = "bytes 0-1/2"
        with mock.patch.object(mirror, "request", return_value=wrong):
            with self.assertRaisesRegex(ValueError, "range"):
                mirror.download(VERSION, name, (len(self.data[name]), sha(self.data[name])), part)
        self.assertEqual(part.read_bytes(), b"x")

    def test_live_release_changed_before_activation(self):
        self.upload()
        later = copy.deepcopy(self.records)
        later[0]["draft"] = True
        with mock.patch.object(mirror, "snapshot", side_effect=[self.records, later]):
            with self.assertRaises(ValueError):
                mirror.publish(VERSION, COMMIT, True)
        self.assertFalse(self.final.exists())
        self.assertFalse(self.home.exists())

    def test_switch_failure_retry_and_offline_rollback(self):
        mirror.publish(VERSION, COMMIT, True, True)
        old = self.home.read_bytes()
        nxt = "1.2.4"
        self.data, self.records = release(nxt, "tar.xz")
        save = mirror.save

        def fail_home(path, data, mode=0o600):
            if path == self.home:
                raise OSError("transaction interrupted")
            save(path, data, mode)

        with mock.patch.object(mirror, "save", side_effect=fail_home):
            with self.assertRaises(OSError):
                mirror.publish(nxt, COMMIT, True, True)
        self.assertEqual(old, self.home.read_bytes())
        self.calls.clear()
        mirror.publish(nxt, COMMIT, True, True)
        self.assertEqual([], self.calls)
        self.assertIn(".tar.xz", self.home.read_text())
        # A missing current archive should not prevent a verified rollback.
        (self.final.parent / ("v" + nxt) / next(iter(self.data))).unlink()
        with mock.patch.object(mirror, "request", side_effect=AssertionError("offline rollback")):
            mirror.publish(VERSION, COMMIT, True, rollback=True)
        self.assertEqual(old, self.home.read_bytes())
        self.assertTrue((self.final.parent / ("v" + nxt)).is_dir())
        self.assertTrue(self.final.is_dir())

    def test_manual_site_adoption_and_rollback(self):
        self.final.mkdir(parents=True)
        prior = self.records
        for name, data in self.data.items():
            (self.final / name).write_bytes(data)
        old = mirror.index(VERSION, self.data)
        self.home.write_bytes(old)
        nxt = "1.2.4"
        self.data, self.records = release(nxt)
        self.upload(nxt)

        def history(url, offset=0):
            if url == mirror.API + "/releases/tags/v" + VERSION:
                return Reply(json.dumps(prior[0]).encode())
            if url == mirror.API + "/git/ref/tags/v" + VERSION:
                return Reply(json.dumps(prior[1]).encode())
            return self.request(url, offset)

        with mock.patch.object(mirror, "request", side_effect=history):
            mirror.publish(nxt, COMMIT, True)
        self.assertEqual([], self.calls)
        self.assertEqual((self.private / ("v" + VERSION + ".index.html")).read_bytes(), old)
        with mock.patch.object(mirror, "request", side_effect=AssertionError("offline rollback")):
            mirror.publish(VERSION, COMMIT, True, rollback=True)
        self.assertEqual(old, self.home.read_bytes())

    def test_private_damage_remediated_public_damage_preserved(self):
        self.upload()
        stage = self.private / ("v" + VERSION + ".stage")
        stage.mkdir()
        name = next(iter(self.data))
        (stage / name).write_bytes(b"damaged")
        mirror.publish(VERSION, COMMIT, True)
        self.assertEqual((self.final / name).read_bytes(), self.data[name])
        (self.final / name).write_bytes(b"changed")
        with self.assertRaises(ValueError):
            mirror.publish(VERSION, COMMIT, True, True)
        self.assertEqual((self.final / name).read_bytes(), b"changed")
        self.assertEqual([], self.calls)

    def test_existing_public_conflict_symlink_and_lock(self):
        self.home.write_bytes(b"other site")
        with self.assertRaises(ValueError):
            mirror.publish(VERSION, COMMIT, True, True)
        self.assertEqual(self.home.read_bytes(), b"other site")
        self.home.unlink()
        inbox = self.upload()
        file = inbox / "SHA256SUMS"
        file.rename(self.private / "alias")
        file.symlink_to(self.private / "alias")
        with self.assertRaises(ValueError):
            mirror.publish(VERSION, COMMIT, True)
        with mirror.exclusive():
            with self.assertRaises(BlockingIOError):
                mirror.publish(VERSION, COMMIT, True)
        file.unlink()
        mirror.publish(VERSION, COMMIT, True, True)
        (self.final / "unrelated").write_bytes(b"keep")
        with self.assertRaises(ValueError):
            mirror.publish(VERSION, COMMIT, True)
        self.assertEqual((self.final / "unrelated").read_bytes(), b"keep")


if __name__ == "__main__":
    unittest.main(verbosity=2)
