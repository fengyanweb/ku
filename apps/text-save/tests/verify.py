"""Run in a fresh owner-only scratch directory. No caller-specified file targets."""
from pathlib import Path
import os
import subprocess
import sys
import tempfile
import shutil

HERE = Path(__file__).resolve().parents[1]


def verify(ku, root):
    def run(*args, reject=False):
        result = subprocess.run(args, cwd=root, capture_output=True, timeout=90, stdin=subprocess.DEVNULL)
        if (result.returncode != (1 if reject else 0)) or (reject and not result.stderr):
            raise RuntimeError((result.returncode, result.stdout[:500], result.stderr[:1400]))
    vendor = root / "vendor"
    vendor.mkdir()
    shutil.copy2(HERE/"ku.mod", vendor/"ku.mod")
    shutil.copytree(HERE/"src", vendor/"src")
    (root/"ku.mod").write_text('name = "writer"\nversion = "0.1.0"\nroot = "src"\nmain = "main.ku"\n')
    (root/"src").mkdir()
    shutil.copy2(HERE/"tests/update.ku",root/"src/main.ku")
    run(ku, "i", "./vendor")
    run(ku, "check", "--locked", "--deny-unused")
    exe = root/"src"/("writer.exe" if os.name=="nt" else "writer")
    run(ku, "build", "--offline", "--release", "-o", exe)
    target = root/"待处理 文本.txt"
    for mode in ["append", "replace"]:
        run(exe,mode,target,"never",reject=True)
        assert not target.exists()
        run(exe,mode,root,"never",reject=True)
    target.write_bytes(b"before")
    with target.open("rb") as previous:
        if os.name!="nt":
            run(exe,"replace",target,"新内容🙂")
            assert previous.read()==b"before"
    if os.name=="nt":
        run(exe,"replace",target,"新内容🙂")
    run(exe,"append",target,"\n尾行")
    run(exe,"append",target,"")
    saved="新内容🙂\n尾行".encode()
    assert target.read_bytes()==saved
    run(exe,"nul",target,"never",reject=True)
    assert target.read_bytes()==saved
    if os.name!="nt":
        for mode in ["append", "replace"]:
            run(exe,mode,target.name,"never",reject=True)
            link = root/"alias"
            link.symlink_to(target)
            run(exe,mode,link,"never",reject=True)
            link.unlink()
            os.link(target,link)
            run(exe,mode,target,"never",reject=True)
            link.unlink()
            target.chmod(0o400)
            run(exe,mode,target,"never",reject=True)
            target.chmod(0o600)
            assert target.read_bytes()==saved
        fixed=root/("m"*249)
        fixed.write_bytes(b"old")
        run(exe,"replace",fixed,"never",reject=True)
        assert fixed.read_bytes()==b"old"
    run(exe,"replace",target,"")
    assert target.read_bytes()==b"" and not list(root.glob("*.ku-*"))
    print("PASS UTF-8, append, atomic replace, empty, NUL, missing, wrong type, failed staging and non-regular paths")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="ku 本地写入 ") as td:
        verify(Path(sys.argv[1]).resolve(strict=True), Path(td).resolve())
