"""Exercise the real CLI file boundary and preserve non-leading U+FEFF."""
import argparse
import codecs
import json
from pathlib import Path
import subprocess
import tempfile


def check(ku, exe, base):
    source = base / "报表.csv"
    for heading in ("城市", '"城市"'):
        body = (heading + ',值\r\n"甲\ufeff",2\r\n\ufeff乙,3\r\n').encode()
        raw = codecs.BOM_UTF8 + body
        source.write_bytes(raw)
        args = [source, "--select", "城市", "--format", "json"]
        native = subprocess.check_output([exe, *args], timeout=10)
        other = subprocess.check_output([ku, "run", "--offline", "--", *args], timeout=15)
        expected = [{"城市": "甲\ufeff"}, {"城市": "\ufeff乙"}]
        if native != other or json.loads(native) != expected or source.read_bytes() != raw:
            raise AssertionError((source, native, other))
    source.write_text("\ufeff\ufeff城市\n甲\n", encoding="utf-8")
    data = subprocess.check_output([exe, source, "--format", "json"], timeout=10)
    if json.loads(data) != [{"\ufeff城市": "甲"}]:
        raise AssertionError("more than one signature stripped")
    print("csv BOM OK: quoted + unquoted, embedded data, one signature, interpreter and native")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("ku", type=Path)
    parser.add_argument("executable", type=Path)
    ns = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        check(ns.ku.resolve(strict=True), ns.executable.resolve(strict=True), Path(directory))
