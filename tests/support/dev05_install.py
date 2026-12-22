"""Black-box checks for a moved project and a replaced or damaged local package."""
import os
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tempfile


def test(ku, base):
    cwd = base/"hello"
    cwd.mkdir()

    def invoke(*args, fail=False):
        r = sp.run([ku, *args], cwd=cwd, stdin=sp.DEVNULL, capture_output=True, timeout=45)
        if fail:
            assert r.returncode == 1 and r.stderr, (args, r.returncode, r.stdout, r.stderr)
            print('rejected', *args, r.stderr.decode().splitlines()[0][:200])
        elif r.returncode:
            raise AssertionError((args, r.returncode, r.stdout, r.stderr))
        return r.stdout

    def build(want):
        exe = cwd/("daily.exe" if os.name == "nt" else "daily")
        invoke("build", "--offline", "-o", exe)
        assert sp.check_output([exe], cwd=cwd, timeout=10) == want
        assert invoke("run", "--offline") == want

    invoke("init")
    invoke("init", fail=True)
    lang = cwd/"src/main.ku"
    target = cwd/"my-lib"
    (target/"src").mkdir(parents=True)
    (target/"ku.mod").write_text('name = "customer"\nversion = "0.1.0"\nroot = "src"\ntype = "lib"\n')
    package = target/"src/fee.ku"
    original = 'fn Price(): int { return 4 }\n'
    package.write_text(original)
    invoke("i", "./my-lib")
    source = 'import { Price } from "@customer/fee"\nfn main() { println(Price()) }\n'
    lang.write_text(source)
    invoke("check")
    lock = (cwd/"ku.lock").read_bytes()
    invoke("check", "--locked")
    build(b"4\n")
    before = cwd
    cwd = base/"新 位置"
    before.rename(cwd)
    lang = cwd/lang.relative_to(before)
    package = cwd/package.relative_to(before)
    shutil.rmtree(cwd/".ku")
    invoke("i", "--locked")
    build(b"4\n")
    assert (cwd/"ku.lock").read_bytes() == lock

    def cached():
        paths = list((cwd/".ku/cache/packages/customer").glob("*/src/fee.ku"))
        return next(p for p in paths if p.read_text() == original)

    snapshot = cached()
    assert not snapshot.samefile(package)
    snapshot.write_text(original.replace('4', '9'))
    assert package.read_text() == original
    invoke("build", "--offline", "-o", "bad", fail=True)
    assert not (cwd/"bad").exists()
    shutil.rmtree(cwd/".ku/cache")
    invoke("i", "--locked")
    build(b"4\n")
    package.write_text(original.replace("4", "7"))
    invoke("i", "--locked", fail=True)
    assert (cwd/"ku.lock").read_bytes() == lock
    invoke("i")
    invoke("check")
    assert (cwd/"ku.lock").read_bytes() != lock
    build(b"7\n")
    module = cwd/"src/amount.ku"
    module.write_text("fn Amount(): int { return 3 }\n")
    lang.write_text('import { Amount } from "amount"\nfn main() { println(Amount()) }\n')
    invoke("check")
    build(b"3\n")
    module.rename(module.with_name("newname.ku"))
    invoke("check", fail=True)
    lang.write_text(lang.read_text().replace('"amount"', '"newname"'))
    invoke("check")
    build(b"3\n")
    module = cwd/"src/newname.ku"
    module.write_text('import { Amount } from "newname"\nfn Amount(): int { return 2 }\n')
    invoke("check", fail=True)
    module.unlink()
    invoke("build", "--offline", "-o", "gone", fail=True)
    assert not (cwd/"gone").exists()
    print("PASS creation, lock, corruption, offline, relocation, module change, cycle, rename and removal")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="ku developer ") as tmp:
        test(Path(sys.argv[1]).resolve(strict=True), Path(tmp).resolve())
