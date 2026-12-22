"""Instrument emitted C only. Validate ledger balance under each text allocation failure."""
from pathlib import Path
import os
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent

def fixture(file, key):
    text = (ROOT / file).read_text(encoding='utf-8')
    return text.split(f'pub const {key}: &str = r#"', 1)[1].split('"#;', 1)[0]

def once(text, key, value):
    assert text.count(key) == 1, key
    return text.replace(key, value)

def instrument(text):
    pre = fixture('native_pg_harness.rs', 'NATIVE_THREAD_LIFECYCLE_HARNESS')
    pre += fixture('native_task_ledger.rs', 'LEDGER_LOCK')
    pre += fixture('native_allocation_harness.rs', 'ALLOCATION_HOOK')
    pre += fixture('native_task_ledger.rs', 'LOCKED_ALLOCATIONS')
    pre += '\nstatic unsigned charged, reject_at;\n'
    text = once(text,'typedef struct KuString {',pre+'typedef struct KuString {')
    # The normal synchronous-helper bridge locally redefines allocator macros.
    # Preserve the harness around those definitions and restore it afterwards.
    anchor = '#define malloc(bytes) __ku_task_sync_malloc(bytes)'
    text = once(text,anchor,'#undef malloc\n#undef calloc\n#undef realloc\n'+anchor)
    anchor = '#undef ku_error_clone'
    text = once(text,anchor,anchor+'\n#define malloc fixture_malloc\n#define calloc fixture_calloc\n#define realloc fixture_realloc\n')
    anchor = 'allocation->reserving = true;'
    text = once(text,anchor,'''if (++charged == reject_at) { allocation->status=9u; return false; }
    '''+anchor)
    text = once(text, 'int main(void) {','static int fixture_source_main(void) {')
    return text+'''
int main(int argc,char** argv) {
  CHECK(argc==2);
  reject_at=(unsigned)atoi(argv[1]);
  int rc=fixture_source_main();
  FixtureLedger ledger=fixture_ledger();
  CHECK(!ledger.allocations && !ledger.bytes && !ledger.overflow);
  CHECK(!ku_task_root_driver.resident && !ku_task_root_driver.reserved_bytes);
  CHECK(!__ku_task_sync_allocation.reserve && !__ku_transform_owner);
  CHECK(reject_at ? (rc!=0 && charged>=reject_at) : rc==0);
  printf("FINISHED %u\\n",charged);
  return 0;
}
'''

def main():
    ku=Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='ku06-owners-') as temp:
        root=Path(temp)
        def execute(*args):
            result=subprocess.run(args,cwd=root,capture_output=True,timeout=90,
                env=dict(os.environ,UBSAN_OPTIONS='halt_on_error=1',ASAN_OPTIONS='halt_on_error=1'))
            assert result.returncode==0,(args,result.returncode,result.stdout[-180:],result.stderr[-1024:])
            return result
        src = '''async fn main():null! {
            value="___abc___def___"
            pieces=value.split("___")
            text=pieces.join("-")
            println(text.upper().replace("D","中").slice(1,6)?)
            try { text.slice(1,500)? } catch(e) {println(e.code)}
            xs=[1,2,3]
            println(xs.map(fn(x:int):int {return x+1}).try_get(2)?)
            println("SPACESokSPACES".trim())
            return ok(null)
        }'''.replace('SPACES','　'*1026)
        (root/'main.ku').write_text(src,encoding='utf-8')
        reference=execute(ku,'run','main.ku').stdout
        execute(ku,'build','--native','main.ku')
        test=instrument((root/'main.c').read_text())
        (root/'gate.c').write_text(test)
        for san in [False,True]:
            flags=['-O1','-fsanitize=address,undefined','-fno-sanitize-recover=all','-fno-omit-frame-pointer'] if san else ['-O2']
            execute('cc','-std=c11',*flags,'gate.c','-lm','-o','gate')
            normal=execute('./gate','0')
            assert normal.stdout.startswith(reference) and not normal.stderr, normal
            count=int(re.fullmatch(rb'FINISHED (\d+)\n',normal.stdout[len(reference):]).group(1))
            assert 7 <= count < 64,count
            for i in range(1,count+1):
                failure=execute('./gate',str(i))
                assert b'FINISHED ' in failure.stdout
                assert b'AddressSanitizer' not in failure.stderr and b'UndefinedBehaviorSanitizer' not in failure.stderr
            print('PASS',flags,'balanced allocations and tickets, normal and',count,'rejected reservations',flush=True)

if __name__=='__main__':
    main()
