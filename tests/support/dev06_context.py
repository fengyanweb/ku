"""Check the same checked expression across modules, package boundaries and handlers."""
from pathlib import Path
import argparse
import subprocess
import tempfile

def test(ku, fast):
    with tempfile.TemporaryDirectory(prefix="Ku 模块 ") as temp:
        root = Path(temp)
        def run(*args, fail=False):
            r = subprocess.run([str(a) for a in args], cwd=root, capture_output=True,
                               stdin=subprocess.DEVNULL, timeout=85)
            if fail:
                assert r.returncode != 0 and r.stderr, args
            else:
                assert not r.returncode and not r.stderr, (args, r.stdout[:120], r.stderr[:500])
            return (r.stderr if fail else r.stdout).decode().replace('\r\n', '\n')
        def exercise(name, expected):
            run(ku, 'check', '--locked')
            if fast:
                run(ku,'build','--native','--locked','src/main.ku')
            else:
                assert run(ku, 'run', '--locked') == expected
                for flags in [[],['--release'],['--backend','runner','--release']]:
                    exe = root / 'program'
                    run(ku, 'build', '--offline', *flags, '-o', exe)
                    assert run(exe)==expected
                    exe.unlink()
            print('PASS',name,flush=True)
        src=root/'src'
        lib=root/'words'
        src.mkdir()
        (lib/'src').mkdir(parents=True)
        (root/'ku.mod').write_text('name = "example"\nversion = "0.1.0"\nroot = "src"\nmain = "main.ku"\n')
        (lib/'ku.mod').write_text('name = "words"\nversion = "0.1.0"\nroot = "src"\ntype = "lib"\n')
        (lib/'src'/'text.ku').write_text('fn Clean(text: str): str {return text.trim()}\n')
        run(ku,'i','./words')
        main = src/'main.ku'
        main.write_text('''import {Clean} from "@words/text"
async fn main(): null! {
    line = Clean("  中文  ")
    println(line)
    return ok(null)
}
''')
        exercise('package helper', '中文\n')
        main.write_text('''async fn main(): null! {
    parts = "  1 :: 2 ".split("::")
    n = parts[0].trim().parse_int()?
    println(n)
    println(parts[1].trim())
    println(parts.join("+"))
    return ok(null)
}
''')
        exercise('preserve source after index', '1\n2\n  1 + 2 \n')
        body='''import {http} from "std"
fn main():null! {
    service = http.service()
    async fn handle(req:HttpRequest):HttpResponse! {
        try {
            n=req.body.trim().parse_int()?
            return ok(http.text(str(n)))
        } catch (e) {
            return ok(http.text(400,e.message))
        }
    }
    service.post("/convert",handle)
    service.listen("127.0.0.1:8080")?
    return ok(null)
}
'''
        main.write_text(body)
        run(ku,'check','--locked')
        run(ku,'build','--native','--locked','src/main.ku')
        for bad, message in [('return ok(3)', 'expected object! but got int!'),
                             ('println("missing")', 'must return object!')]:
            main.write_text(body.replace('return ok(http.text(400,e.message))',bad))
            error=run(ku,'check','--locked',fail=True)
            assert message in error and 'main.ku' in error,error
        print('PASS response returned on both paths, reject fallthrough and wrong type')
        # A request projection stays a str even for a computed key. Ordinary
        # object indexing must retain its strict missing-key behavior.
        main.write_text('''import {http} from "std"
fn main():null! {
    app = http.service()
    fn read(req: HttpRequest): HttpResponse {
        key = "term"
        return http.text(req.query[key] + req.headers["marker"] + req.params["id"] + req.query.term)
    }
    async fn child(req: HttpRequest): HttpResponse! {
        key = "term"
        return ok(http.text(req.query[key] + req.headers["marker"] + req.params["id"] + req.query.term))
    }
    app.get("/sync", read)
    app.get("/async", child)
    app.listen("127.0.0.1:8080")?
    return ok(null)
}
''')
        run(ku, 'check', '--locked')
        run(ku, 'build', '--native', '--locked', 'src/main.ku')
        if not fast:
            run(ku, 'build', '--offline', '--release', '-o', root/'maps')
        print('PASS sync and async request field and string-key projections')

if __name__=='__main__':
    arg=argparse.ArgumentParser()
    arg.add_argument('cli',type=Path)
    arg.add_argument('--emit',action='store_true')
    opts=arg.parse_args()
    test(opts.cli.resolve(strict=True),opts.emit)
