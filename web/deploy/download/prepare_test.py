"""Offline tests for the release handoff. No DNS, real upload or account session."""
import argparse
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("prepare", HERE / "prepare.py")
prepare = importlib.util.module_from_spec(spec)
spec.loader.exec_module(prepare)
VERSION, COMMIT = "1.2.3", "a" * 40
TAG = "v" + VERSION


def fixture(sync, root):
    # Local synthetic release with two tar.xz files and no optional extension.
    files = {}
    for system, target in sync.TARGETS.items():
        windows = system.startswith("windows")
        name = "ku-{}-{}.{}".format(VERSION, system, "zip" if windows else "tar.xz")
        files[name] = name.encode()
        files[name + ".manifest.json"] = json.dumps({
            "format": "ku-full-sdk-distribution-v1", "version": VERSION,
            "source_commit": COMMIT, "target": target, "archive": name,
            "size": len(files[name]), "sha256": prepare.sha(files[name]),
            "entry_count": 2, "cli_sha256": "c" * 64, "sdk_library_sha256": "b" * 64,
            "files": {"ku.exe" if windows else "ku": {"sha256": "c" * 64},
                      "libku.rlib": {"sha256": "b" * 64}}, "bundle_id": "d" * 64,
        }).encode()
    files["SHA256SUMS"] = "".join(
        prepare.sha(body) + "  " + name + "\n" for name, body in sorted(files.items())).encode()
    for name, body in files.items():
        (root / name).write_bytes(body)
    release = {
        "id": 99, "url": sync.API + "/releases/99", "html_url": sync.GITHUB + "/tag/" + TAG,
        "target_commitish": COMMIT, "tag_name": TAG, "draft": False, "prerelease": False,
        "published_at": "2027-01-01T00:00:00Z",
        "assets": [{"name": name, "size": len(body), "state": "uploaded",
                    "digest": "sha256:" + prepare.sha(body),
                    "browser_download_url": sync.GITHUB + "/download/" + TAG + "/" + name}
                   for name, body in files.items()]}
    ref = {"ref": "refs/tags/" + TAG, "url": sync.API + "/git/refs/tags/" + TAG,
           "object": {"type": "commit", "sha": COMMIT, "url": sync.API + "/git/commits/" + COMMIT}}
    (root / "github-latest.json").write_text(json.dumps(release))
    (root / "gh-tag.json").write_text(json.dumps(ref))


BRIDGE = """
import assert from 'node:assert/strict';
import {pathToFileURL} from 'node:url';
let input, result, extra;
globalThis.fetch = async r => {
  assert.ok(r instanceof Request);
  return new Response(null,{headers:{'Content-Type':'text/html','ETag':'old'}});
};
globalThis.HTMLRewriter = class {
  on(selector, callback) {
    if(selector === 'a[href]') this.anchor = callback;
    else if(selector === 'div.not-content > details > summary') this.summary = callback;
    else assert.fail(selector);
    return this;
  }
  transform(origin) {
    this.anchor.element({getAttribute:()=>input,setAttribute:(key,val)=>{assert.equal(key,'href'); result=val;}});
    this.summary.element({getAttribute:()=>'astro-a1',after:s=>{extra=s;}});
    return origin;
  }
};
const worker = (await import(pathToFileURL(process.argv[1]))).default;
const github = 'https://github.com/fengyanweb/ku/releases/download/';
const base = 'https://ku-lang.com/download/';
for(const locale of ['zh-cn','en']) {
  for (const [tag,name] of [['v0.0.21','ku-0.0.21-macos-arm64.tar.gz'],['v1.2.3','ku-1.2.3-linux-x64-gnu.tar.xz']]) {
    const path = tag+'/'+name;
    input = github+path;
    result=extra=undefined;
    const resp=await worker.fetch(new Request('https://ku-lang.com/'+locale+'/docs/install/'));
    assert.equal(resp.headers.get('ETag'),null);
    assert.equal(result,base+path);
    assert.ok(extra.includes('https://github.com/fengyanweb/ku/releases/tag/'+tag));
    assert.ok(extra.includes(locale==='zh-cn'?'中国大陆镜像':'Mainland China mirror'));
    const redirect=await worker.fetch(new Request(base+path));
    assert.equal(redirect.headers.get('Location'), github+path);
    for(const href of [base+path,github+path+'?x',github+tag+'/dev.zip',github+'v2.0.0/'+name]) {
      input=href; result=extra=undefined;
      await worker.fetch(new Request('https://ku-lang.com/'+locale+'/docs/install/'));
      assert.equal(result,undefined);
      assert.equal(extra,undefined);
    }
  }
}
"""


class CandidateTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        fixture(sync, self.root)
        no_network = mock.patch("urllib.request.OpenerDirector.open", side_effect=AssertionError("network"))
        no_network.start()
        self.addCleanup(no_network.stop)

    def files(self):
        return prepare.prepare(sync, VERSION, COMMIT, self.root, self.root)

    def test_candidate_and_rollback_files(self):
        out = self.root / "stage"
        contents = self.files()
        prepare.save(contents, out)
        with self.assertRaises(ValueError):
            prepare.save(contents, out)
        rec = json.loads((out / "receipt.json").read_bytes())
        self.assertTrue(rec["requires_separate_site_release"])
        self.assertEqual(rec["state"], "offline-only")
        self.assertEqual((out / "previous/worker.mjs").read_bytes(), (HERE / "worker.mjs").read_bytes())
        for key, digest in rec["files"].items():
            self.assertEqual(prepare.sha((out / key).read_bytes()), digest)
        current = (out / "candidate/worker.mjs").read_text()
        catalog = prepare.read_catalog(sync, current)[0]
        self.assertIn("v0.0.21", catalog)
        self.assertEqual(len(catalog[TAG]), 9)
        sizes = catalog[TAG]
        sums = rec["assets"]["SHA256SUMS"]["sha256"]
        self.assertEqual(prepare.append(sync, current, TAG, sizes, COMMIT, sums), current)
        with self.assertRaises(ValueError):
            prepare.append(sync, current, TAG, sizes, COMMIT, "f"*64)
        with self.assertRaises(ValueError):
            prepare.append(sync, current, "v0.0.21", catalog["v0.0.21"], COMMIT, sums)
        component = (out / "candidate/Downloads.astro").read_text()
        self.assertEqual(component.count(".tar.xz"), 2)
        previous = (out / "previous/Downloads.astro").read_text()
        self.assertEqual(component, previous)
        # The active template uses XZ. Exercise the original gzip transition as well.
        packages = sync.archives(VERSION, sizes)
        legacy = component.replace(".tar.xz", ".tar.gz")
        self.assertEqual(prepare.component_for(legacy, VERSION, packages), component)
        rollback = {key: name.replace(".tar.xz", ".tar.gz") for key, name in packages.items()}
        self.assertEqual(prepare.component_for(component, VERSION, rollback), legacy)
        # Reuse the existing CN/overseas/fallback tests on the generated candidate.
        test = out / "candidate/test.mjs"
        test.write_bytes((HERE / "test.mjs").read_bytes())
        subprocess.run(["node", str(test), str(self.root / "github-latest.json")], timeout=12, check=True)
        subprocess.run(["node", "--input-type=module", "-", str(out / "candidate/worker.mjs")],
                       input=BRIDGE.replace("process.argv[1]", "process.argv[2]").encode(), timeout=8, check=True)

    def test_shipped_catalog_replay(self):
        source = (HERE / "worker.mjs").read_text()
        catalog = prepare.read_catalog(sync, source)[0]
        # Keep the two original delivery formats and the actual 0.0.22 sizes.
        self.assertIn("ku-0.0.21-macos-arm64.tar.gz", catalog["v0.0.21"])
        self.assertIn("ku-0.0.22-macos-arm64.tar.xz", catalog["v0.0.22"])
        frozen = json.dumps(catalog["v0.0.22"], sort_keys=True, separators=(",", ":"))
        self.assertEqual(prepare.sha(frozen.encode()),
                         "651ccb00807565d98a8a203ff847dde97a85e8113f3cc356d9f3a6e705453a25")
        tag = max(catalog, key=lambda v: tuple(map(int, v[1:].split("."))))
        stamps = [line.split() for line in source.splitlines()
                  if line.startswith("// Ku release " + tag + " ")]
        self.assertEqual(len(stamps), 1)
        commit, digest = stamps[0][4:]
        self.assertEqual(prepare.append(sync, source, tag, catalog[tag], commit, digest), source)
        with self.assertRaisesRegex(ValueError, "replace"):
            prepare.append(sync, source, tag, dict(catalog[tag], SHA256SUMS=0), commit, digest)

    def test_development_or_unknown_attachment_refused(self):
        path = self.root / "github-latest.json"
        original = json.loads(path.read_text())
        for change in ({"draft": True}, {"prerelease": True}, {"target_commitish": "e"*40},
                       {"html_url": "https://example.org/"}, {"assets": original["assets"][1:]}):
            path.write_text(json.dumps(dict(original, **change)))
            with self.assertRaises(ValueError):
                self.files()
        dev = dict(original["assets"][0], name="ku-language-1.2.3-dev.vsix",
                   browser_download_url=sync.GITHUB + "/download/" + TAG + "/ku-language-1.2.3-dev.vsix")
        path.write_text(json.dumps(dict(original, assets=original["assets"] + [dev])))
        with self.assertRaisesRegex(ValueError, "unexpected"):
            self.files()

    def test_checksum_and_target_tamper_refused(self):
        path = self.root / "SHA256SUMS"
        path.write_bytes(b"0" * path.stat().st_size)
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            self.files()
        fixture(sync, self.root)
        next(self.root.glob("*.manifest.json")).unlink()
        with self.assertRaises(OSError):
            self.files()

    def test_unreviewed_source_refused(self):
        source = (HERE / "worker.mjs").read_text()
        with self.assertRaisesRegex(ValueError, "original"):
            prepare.read_catalog(sync, source.replace("69443531", "69443530"))
        path = self.root / "ku_mirror.py"
        path.write_text("raise SystemExit(1)")
        with self.assertRaisesRegex(ValueError, "unreviewed"):
            prepare.validator(path)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--release-tool", type=Path, default=prepare.WEB.parent / "scripts/ku_mirror.py")
    sync = prepare.validator(parser.parse_args().release_tool)
    unittest.main(argv=["prepare_test"], verbosity=2)
