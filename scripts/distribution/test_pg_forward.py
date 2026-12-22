"""No cluster or live sockets. Keep the installed PG fixture's wire contract."""
from pathlib import Path
import runpy
import sys
import threading
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[2] / "tests/acceptance"
with patch.object(sys, "path", [str(HERE), *sys.path]):
    Proxy = runpy.run_path(str(HERE / "http_pg_lifecycle.py"))["DatabaseProxy"]


def frame(tag, payload):
    return tag + (4 + len(payload)).to_bytes(4, "big") + payload


class Forwarding(unittest.TestCase):
    def setUp(self):
        self.proxy = object.__new__(Proxy)
        self.proxy.dropped = threading.Event()
        self.proxy.drop_insert = threading.Event()
        self.out = []

    def sendall(self, packet):
        self.out.append(bytes(packet))

    def transfer(self, data, width):
        pending = bytearray()
        for start in range(0, len(data), width):
            if not self.proxy.forward_response(self, pending, data[start:start + width]):
                return False
        self.assertFalse(pending)
        return True

    def test_rows_are_batched_per_read(self):
        reply = frame(b"D", b"x" * 64) * 10000 + frame(b"C", b"SELECT 10000\0") + frame(b"Z", b"I")
        for width in (1024, 8192, 65536):
            self.out.clear()
            self.assertTrue(self.transfer(reply, width))
            self.assertEqual(b"".join(self.out), reply)
            self.assertEqual(len(self.out), (len(reply) + width - 1) // width)

    def test_drop_only_confirmed_insert_even_when_fragmented(self):
        first = frame(b"D", b"INSERT 0 1\0") + frame(b"C", b"SELECT 1\0")
        reply = first + frame(b"C", b"INSERT 0 1\0") + frame(b"Z", b"I")
        for width in range(1, len(reply) + 1):
            self.proxy.drop_insert.set()
            self.proxy.dropped.clear()
            self.out.clear()
            self.assertFalse(self.transfer(reply, width))
            self.assertEqual(b"".join(self.out), first)
            self.assertTrue(self.proxy.dropped.is_set())
            self.assertFalse(self.proxy.drop_insert.is_set())
            self.out.clear()
            self.assertTrue(self.transfer(reply, width))
            self.assertEqual(b"".join(self.out), reply)

    def test_keep_frame_bounds(self):
        for n in (3, 2 * 1024 * 1024 + 1):
            with self.assertRaisesRegex(RuntimeError, "frame exceeds bound"):
                self.transfer(b"D" + n.to_bytes(4, "big"), 1)
        self.assertFalse(self.out)
