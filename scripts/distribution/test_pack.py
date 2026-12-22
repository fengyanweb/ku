"""Local fixtures only. Exercise archive handling without requiring cross toolchains."""
from pathlib import Path
import os
import runpy
import sys
import tempfile
import unittest
from unittest.mock import patch

here = Path(__file__).resolve().parent
with patch.dict(sys.modules, {"fcntl": None}):
    v = runpy.run_path(str(here / "verify.py"))
    b = runpy.run_path(str(here / "build.py"))
p = v["tools"]


class ArchiveTest(unittest.TestCase):
    def test_round_trip(self):
        for target in p["TARGETS"].values():
            with self.subTest(target=target), tempfile.TemporaryDirectory() as tmp:
                d = Path(tmp)
                root = d / target
                root.mkdir()
                (root / "文 件").write_bytes(b"sample")
                first = d / p["pack_names"](target, "1.2.3")
                second = d / ("second-" + first.name)
                index = p["files"](root)
                p["archive"](root, index, first)
                os.utime(root / "文 件", (946684800, 946684800))
                p["archive"](root, index, second)
                self.assertEqual(first.read_bytes(), second.read_bytes())
                dest = d / "out" / target
                v["unpack"](first, dest, {"files": index})
                self.assertEqual(p["files"](dest), index)
                with self.assertRaisesRegex(ValueError, "inventory"):
                    v["unpack"](first, dest, {"files": {"other": {}}})
                with self.assertRaisesRegex(ValueError, "invalid member"):
                    v["unpack"](first, dest, {"files": {"../other": {}}})
                index["文 件"]["size"] = 999
                with self.assertRaisesRegex(ValueError, "hash mismatch"):
                    v["unpack"](first, d / "bad" / target, {"files": index})

    @unittest.skipUnless(os.name == "posix", "mirror runs on Unix")
    def test_same_names_as_mirror(self):
        mirror = runpy.run_path(str(here.parent / "ku_mirror.py"))
        self.assertEqual(p["TARGETS"], mirror["TARGETS"])
        names = {k: p["pack_names"](t, "1.2.3") for k, t in p["TARGETS"].items()}
        self.assertEqual(names, mirror["archives"]("1.2.3", names.values()))

    def test_refuse_wrong_host(self):
        with patch("platform.system", return_value="Darwin"), patch("platform.machine", return_value="arm64"):
            for target in p["TARGETS"].values():
                if "darwin" not in target:
                    with self.assertRaisesRegex(ValueError, "native host"):
                        b["host"](target)

    def test_reject_ambiguous_manifest_and_nonrelease(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "bad"
            path.write_text('{"target": 1, "target": 2}')
            with self.assertRaisesRegex(ValueError, "duplicate"):
                p["load"](path)
            with self.assertRaisesRegex(ValueError, "version"):
                p["pack_names"]("aarch64-apple-darwin", "1.2.3-dev")


if __name__ == "__main__":
    unittest.main()
