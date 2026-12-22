"""Distribution path checks isolate each verified upstream object."""
import hashlib
from pathlib import Path
import runpy
import unittest
from unittest.mock import patch


pack = runpy.run_path(str(Path(__file__).with_name("pack.py")))
is_local_path = pack["is_local_path"]
MAGIC = b"!<arch>\n"
OBJECT = b"prefix\x00C:\\Users\\vendor\\build.o\x00C:\\Users\\vendor\\input.asm\x00"


def member(payload):
    return (b"foo.o/".ljust(48) + str(len(payload)).encode().ljust(10) + b"`\n"
            + payload + b"\n" * (len(payload) % 2))


class VendorPaths(unittest.TestCase):
    def test_only_entire_verified_object_is_exempt(self):
        pins = {hashlib.sha256(OBJECT).hexdigest()}
        with patch.dict(is_local_path.__globals__, RING_OBJECTS=pins):
            archive = MAGIC + member(b"ordinary") + member(OBJECT)
            self.assertFalse(is_local_path(archive + member(OBJECT)))
            self.assertTrue(is_local_path(OBJECT))
            self.assertTrue(is_local_path(archive.replace(b"prefix", b"tamper")))
            self.assertTrue(is_local_path(archive + member(b"/Users/me/source")))
            self.assertTrue(is_local_path(MAGIC + member(OBJECT + b"extra")))
            self.assertTrue(is_local_path(archive[:-2]))
            self.assertTrue(is_local_path(archive.replace(b"foo.o/", b"bad.o/") + b"/home/me/a"))

    def test_unverified_markers(self):
        self.assertFalse(is_local_path(b"normal/path\x00Users should install Ku"))
        for data in (OBJECT, b"/home/person/a", b"/private/var/folders/abc",
                     rb"C:\Users\b\p\ring\pregenerated\abc.o", b"/Users/name/a", b"c:/Users/me/x"):
            with self.subTest(data=data):
                self.assertTrue(is_local_path(data))
                self.assertTrue(is_local_path(MAGIC + member(data)))
                self.assertTrue(is_local_path(MAGIC + b"broken" + data))


if __name__ == "__main__":
    unittest.main()
