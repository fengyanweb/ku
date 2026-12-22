"""Stage an isolated entry checker from the exact modules used in the generated service."""
from pathlib import Path
import re
import argparse
import hashlib
import json

def stage(upstream, out, lock, seal):
    if upstream.resolve(strict=True) != upstream or hashlib.sha256(lock.read_bytes()).hexdigest() != seal:
        raise ValueError("unknown project source or seal")
    staged = json.loads(lock.read_bytes())["profiles"]["service"]["assembly"]["staged"]
    def source(key):
        file = upstream / key
        if file.resolve(strict=True) != file or hashlib.sha256(file.read_bytes()).hexdigest() != staged[key]:
            raise ValueError(("unverified input", key))
        return file.read_bytes()
    pending = {"src/main.ku": Path(__file__).with_name('entry.ku').read_bytes()}
    def collect(buf):
        for name in re.findall(rb'"\./([a-zA-Z0-9_]+\.ku)"', buf):
            key = 'src/' + name.decode()
            if key not in pending:
                pending[key] = source(key)
                collect(pending[key])
    collect(pending["src/main.ku"])
    for key in ("ku.mod", "ku.lock", "src/host.c", "src/host.h", "src/sha256.c", "src/ku.interop"):
        pending[key] = source(key)
    out.mkdir(mode=0o700)
    (out/'src').mkdir()
    for key, data in pending.items():
        (out/key).write_bytes(data)
    print(len(pending), "checked entry dependencies and test inputs")

if __name__ == "__main__":
    parser=argparse.ArgumentParser()
    for key in ("upstream", "out", "lock"):
        parser.add_argument("--"+key, type=Path, required=True)
    parser.add_argument("--seal", required=True)
    stage(**vars(parser.parse_args()))
