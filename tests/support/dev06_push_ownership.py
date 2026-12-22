"""Native-only failure diagnostics. Never used for performance scoring."""
from pathlib import Path
import os, subprocess, tempfile, re, runpy, sys, hashlib
here=Path(__file__).resolve().parent
ku=Path(sys.argv[1]).resolve(strict=True)
tools=runpy.run_path(str(here/'dev06_ownership.py'))
def instrument(src):
    c=tools['instrument'](src)
    marker='if (++charged == reject_at) { allocation->status=9u; return false; }'
    c=tools['once'](c,marker,'')
    # Fail only malloc after the budget has approved the buffer or the string.
    # This keeps both the rejection recovery and the actual reservation rollback.
    for function,old,new in [
      ('ku_task_host_allocate_array','void* data=malloc(bytes);','void* data=(++charged==reject_at) ? NULL : malloc(bytes);'),
      ('ku_task_host_clone_string','uint8_t* bytes=(uint8_t*)malloc(capacity);','uint8_t* bytes=(++charged==reject_at) ? NULL : (uint8_t*)malloc(capacity);')]:
        pos=c.index('static uint32_t '+function+'(')
        end=c.index('\n}',pos)
        c=c[:pos]+tools['once'](c[pos:end],old,new)+c[end:]
    return c
source='''async fn main():null! {
    left = "甲,乙".split(",")
    word = " z ".trim().replace("z","丙")
    right = left.push(word)
    println(right.join("/"))
    println(left.join("/"))
    println(word)
    return ok(null)
}
'''
want='甲/乙/丙\n甲/乙\n丙\n'.encode()
with tempfile.TemporaryDirectory(prefix="ku-push-") as d:
    root=Path(d)
    def run(*argv):
        r=subprocess.run(argv,cwd=root,stdin=subprocess.DEVNULL,capture_output=True,timeout=50,env=dict(os.environ,UBSAN_OPTIONS='halt_on_error=1',ASAN_OPTIONS='halt_on_error=1'))
        assert not r.returncode,(argv,r.returncode,r.stdout[-250:],r.stderr[-900:])
        return r
    (root/'main.ku').write_text(source)
    assert run(ku,'run','main.ku').stdout==want
    run(ku,'build','--native','main.ku')
    native=(root/'main.c').read_text()
    print('Ku',ku,hashlib.sha256(ku.read_bytes()).hexdigest(),flush=True)
    print('C',hashlib.sha256(native.encode()).hexdigest(),flush=True)
    (root/'gate.c').write_text(instrument(native))
    for flags in [['-O2'],['-O1','-fno-omit-frame-pointer','-fsanitize=address,undefined','-fno-sanitize-recover=all']]:
        run('cc','-std=c11',*flags,'gate.c','-lm','-o','gate')
        normal=run('./gate','0')
        assert normal.stdout==want+b'FINISHED 4\n' and not normal.stderr,(normal.stdout,normal.stderr)
        for n in range(1,5):
            bad=run('./gate',str(n))
            assert b'FINISHED' in bad.stdout and b'array allocation failed' in bad.stderr,(bad.stdout,bad.stderr)
            assert b'AddressSanitizer' not in bad.stderr and b'UndefinedBehaviorSanitizer' not in bad.stderr,bad.stderr
        print('PASS',flags,'one destination allocation / three owned strings, 4 rejections, zero live allocations, tickets or reserved bytes',flush=True)
