"""Relocation tests for the Apple SDK, with real loader metadata and signatures."""
from pathlib import Path
import os
import platform
import runpy
import shutil
import subprocess
import tempfile
import unittest

mac = runpy.run_path(str(Path(__file__).with_name("macos.py")))


@unittest.skipUnless(platform.system() == "Darwin", "Apple loader and codesign required")
class RelocationTests(unittest.TestCase):
    def test_relocate_only_the_unpublished_copy(self):
        with tempfile.TemporaryDirectory(prefix="发行 路径 ") as name:
            root = Path(name).resolve()
            cargo, stage = root / "profile", root / "sdk"
            for base in (cargo, stage):
                (base / "deps").mkdir(parents=True)
            source = cargo / "deps/libfixture.dylib"
            dest = stage / "deps" / source.name
            subprocess.run(["clang", "-dynamiclib", "-x", "c", "-", "-o", source],
                           input=b"int twice(int n) { return n * 2; }", check=True, timeout=30)
            before = source.read_bytes()
            self.assertIn(os.fsencode(source), before)
            os.link(source, dest)
            with self.assertRaisesRegex(ValueError, "isolated"):
                mac["relocate"](stage, cargo)
            dest.unlink()
            shutil.copy2(source, dest)
            sig = mac["relocate"](stage, cargo)
            self.assertEqual(sig[source.name], mac["text_digest"](source))
            self.assertEqual(before, source.read_bytes())
            self.assertNotIn(os.fsencode(source), dest.read_bytes())
            self.assertIn(b"@rpath/libfixture.dylib", dest.read_bytes())
            with self.assertRaisesRegex(ValueError, "isolated"):
                mac["relocate"](stage, cargo)


if __name__ == "__main__":
    unittest.main()
