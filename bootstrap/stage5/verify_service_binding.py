"""Exercise the installed service linker without opening a listening socket."""
import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("stage", type=Path)
    p.add_argument("--fixtures", type=Path, required=True)
    options = p.parse_args()
    compiler = options.stage.resolve() / "bin/ku-stage5"
    fixture = options.fixtures.resolve() / "apps/subtool"
    entry = "src/server.ku"
    script = (fixture / entry).read_text()
    signature = hashlib.sha256(script.encode()).hexdigest()
    print("source", signature)
    with tempfile.TemporaryDirectory() as temp:
        work = Path(temp)
        src = work / "app"
        shutil.copytree(fixture, src, ignore=shutil.ignore_patterns(".ku"))
        def check(label, text, reason):
            (src / entry).write_text(text)
            out = work / label
            result = subprocess.run([compiler, "emit-c", entry, "--root", ".", "-o", out],
                                    cwd=src, capture_output=True, timeout=180, check=False)
            if reason:
                assert result.returncode == 1 and not out.exists() and reason in result.stderr, (
                    label, result.returncode, result.stderr[:400])
            else:
                assert result.returncode == 0, result.stderr[:400]
                units = list(out.rglob("emitted.c"))
                assert len(units)>2 and sum(b'ku_http_invoke_' in f.read_bytes() for f in units)==1
            print("PASS",label,flush=True)
        check("valid",script,None)
        check("renamed",script.replace("app.", "listener.").replace("app =", "listener =")
              .replace("handlePayload", "dispatch").replace("convert(req:", "convertBody(req:")
              .replace(", convert)", ", convertBody)"),None)
        for label, before, after, reason in [
            ("capacity", "max_connections: 12", "max_connections: 32769", b"at most 32768"),
            ("receiver", 'app.post("/shift"', 'missing.post("/shift"', b"incorrect server receiver"),
            ("owner", 'payload, job, option, ""', 'payload, job, payload, ""', b"moved parameter"),
            ("binding", "Transform, Millis", "Transform, Millis, Dropped", b"unused import"),
            ("params", 'Transform(payload, job, option, "")', 'Transform(payload, job, option)', b"specified arity"),
        ]:
            assert script.count(before)==1
            check(label,script.replace(before,after),reason)
    assert (fixture / entry).read_text()==script


if __name__=="__main__":
    main()
