"""Task-only nullable arrays must not depend on the synchronous clone ABI."""
import runpy
import subprocess
import sys
import tempfile
from pathlib import Path

CASES = runpy.run_path(str(Path(__file__).with_name("dev07_map.py")))["CASES"]


def check(cli, folder, source, expected, task):
    (folder / "main.ku").write_text(source, encoding="utf-8")

    def run(*args):
        ret = subprocess.run(args, cwd=folder, timeout=45, stdin=subprocess.DEVNULL,
                             capture_output=True)
        assert ret.returncode == 0 and not ret.stderr, (args, ret.stderr[:2000])
        return ret.stdout

    run(cli, "build", "--native", "main.ku")
    c = (folder / "main.c").read_text(encoding="utf-8")
    assert "ku_array_drop_nullable_" in c
    if task:
        assert "ku_array_push_nullable_" not in c
        assert "__ku_array_ops_fail(" not in c
    else:
        assert "__ku_nullable_clone_str(" in c
        assert "ku_array_push_nullable_str(" in c
    run("cc", "-std=c11", "-Werror", "-O2", "main.c", "-o", "app", "-lm")
    assert run(folder / "app") == (expected + "\n").encode()


def main():
    cli = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as root:
        for key in ("optional", "named_optional", "optional_string", "str_null"):
            check(cli, Path(root), *CASES[key], True)
            print("PASS", key, flush=True)
        check(cli, Path(root),
              'fn main() { xs:[str|null]=["a",null] ys=xs.clone() println(ys[0]) println(xs[1]) }',
              "a\nnull", False)
        print("PASS sync nullable clone")


if __name__ == "__main__":
    main()
