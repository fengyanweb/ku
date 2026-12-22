"""Compile the optional CLI without touching the checkout or a user's package cache."""
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
APPS = HERE.parents[1]


def stage(tmp):
    shutil.copytree(HERE / "src", tmp / "src")
    shutil.copyfile(HERE.parent / "src/options.ku", tmp / "src/options.ku")
    shutil.copyfile(HERE / "ku.mod", tmp / "ku.mod")
    shutil.copytree(HERE / "spool", tmp / "spool")
    for name, source in [("stats", "stats"), ("kit", "kit"), ("fileblock", "file-stream")]:
        folder = tmp / "vendor" / name
        shutil.copytree(APPS / source / "src", folder / "src")
        shutil.copyfile(APPS / source / "ku.mod", folder / "ku.mod")


def build(ku, dest):
    dest.parent.mkdir(exist_ok=True, parents=True)
    if dest.exists() or dest.is_symlink():
        raise ValueError("choose a new output filename")
    with tempfile.TemporaryDirectory(prefix="stream ") as tmpdir:
        tmp = Path(tmpdir)
        stage(tmp)
        shutil.copyfile(HERE / "ku.lock", tmp / "ku.lock")
        env = {**os.environ, "CARGO_NET_OFFLINE": "true"}
        for args in (["i", "--locked"], ["fmt", "--check"],
                     ["check", "--offline", "--deny-unused"],
                     ["build", "--release", "--offline", "-o", dest]):
            subprocess.run([ku, *args], check=True, timeout=90, cwd=tmp, env=env)


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("usage: build.py KU NEW_EXECUTABLE")
    build(Path(sys.argv[1]).absolute(), Path(sys.argv[2]).absolute())
