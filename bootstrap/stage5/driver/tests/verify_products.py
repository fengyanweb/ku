"""Cross-check finite aggregate and scoped await lowering with detached native executables."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import tempfile


# Supplemental programs are never counted in the original 156.
GOOD = {
    'enum_union': ('enum E{V(n:int)} fn main(){a:E|int=E.V(7) println(a==E.V(7))}', 'true\n'),
    'unused_borrow': ('fn make(&s:str):fn():int{return fn():int{return 1}} '
                      'fn main(){s="v" c=make(s) println(c())}', '1\n'),
    'slots': ('fn make(x:int):fn(int):int{return fn(y:int):int{return x+y}} '
              'fn main(){a=make(11) b=make(-8) println(a(3)) println(b(2))}', '14\n-6\n'),
    'callback': ('fn main(){x=12 f=fn(n:int):int{return n+x} a=[f] x=4 println(a[0](5))}', '9\n'),
    'nested': ('fn id<T>(v:T):T{return v} fn main(){r={child:{v:"中"}} '
               's=id(r.clone()) r.child.v="文" println(s.child.v) println(r.child.v)}', '中\n文\n'),
    'borrow': ('fn read<T>(&v:T):T{return v.clone()} fn main(){r={n:9} b=read(r) '
               'b.n=10 println(b.n) println(r.n)}', '10\n9\n'),
    'continuation': ('async fn keep<T>(a:T):T!{return ok(a)} async fn main():null!{'
                     'a:[[[[int]]]]=[[[[7],[]]]] b=(await keep(a))? '
                     'println(b.len()) return ok(null)}', '1\n'),
    'signed': ('async fn id(x:float):float!{return ok(x)} async fn main():null!{'
               'println((await id(-0.0))?) return ok(null)}', '-0\n'),
    'branches': ('struct S { v:int } fn choose(b:bool):S|str{if(b){return S{v:4}}return "text"} '
                 'fn main(){println(choose(false)) println(choose(true))}', 'text\nS { v: 4 }\n'),
    'control': ('fn main(){n=0 while(n<6){n+=1 if(n==3) continue if(n==5) break println(n)}}', '1\n2\n4\n'),
    'enum_case': ('enum Box{Item(x:int|str)} fn main(){v=Box.Item(17) '
                  'r=match v {Box.Item(n)=>str(n)} println(r)}', '17\n'),
}

BAD = {
    'nested_capture': ('fn make(&s:str):[fn():str]{return [fn():str{return s.clone()}]} '
                       'fn main(){s="v" a=make(s) println(a[0]())}'),
    'nonresult': 'async fn main(){println(2)}',
    'append': 'fn main(){xs=[4] a="a" b="b" a+=b println(b)}',
    'move': 'fn pass<T>(v:T):T{return v} fn main(){r={n:4} x=pass(r) println(r.n)}',
    'borrow_move': 'fn take<T>(&r:T):T{return r} fn main(){o={n:7} v=take(o) println(v.n)}',
    'effect': 'fn f(&x:[int],y:[int]){println(x.len())} fn main(){a=[1] f(a,a)}',
    'callback_arg': 'fn main(){f=fn(n:int):int{return n+1} a=[f] println(a[0]("x"))}',
    'enum_variant': 'enum E{V(v:int)} fn main(){x=E.V("bad") y=match x{E.V(n)=>n} println(y)}',
    'bad_await': 'fn get():int{return 3} async fn main():null!{println(await get()) return ok(null)}',
    'task_result': 'async fn get():int!{return ok("no")} async fn main():null!{println((await get())?) return ok(null)}',
    'branch_move': 'fn main(){o={n:1} f=fn():int{return 1} if(false){b=o} println(o.n) println(f())}',
}

# Public generated application contains no fault-injection code. Compile a
# second, isolated translation unit to drive its actual private poll surface.
POLL = r'''
#define main stage5_program_entry
#include "unit.c"
#undef main
#include <assert.h>
int main(void) {
    KuClosedFrame f={.fuel=20};
    assert(ku_closed_poll(&f,false,false)==KU_CLOSED_PENDING && f.depth==1);
    assert(!ku_closed_take(&f));
    assert(ku_closed_poll(&f,true,false)==KU_CLOSED_CANCELLED && f.depth==0);
    assert(ku_closed_poll(&f,false,false)==KU_CLOSED_CANCELLED && !ku_closed_take(&f));
    f=(KuClosedFrame){.fuel=20};
    assert(ku_closed_poll(&f,false,true)==KU_CLOSED_EXPIRED && !ku_closed_take(&f));
    f=(KuClosedFrame){.fuel=1};
    assert(ku_closed_poll(&f,false,false)==KU_CLOSED_PENDING);
    assert(ku_closed_poll(&f,false,false)==KU_CLOSED_EXHAUSTED && !ku_closed_take(&f));
    f=(KuClosedFrame){.fuel=20};
    while (ku_closed_poll(&f,false,false)==KU_CLOSED_PENDING) {}
    assert(ku_closed_take(&f) && !ku_closed_take(&f));
    assert(ku_closed_poll(&f,false,false)==KU_CLOSED_RETIRED);
    return 0;
}
'''


def invoke(cwd, *args, expected=0):
    p = subprocess.run(args, cwd=cwd, input=b'', capture_output=True, timeout=60)
    if p.returncode != expected or (not expected and p.stderr) or (expected and not p.stderr):
        raise AssertionError((cwd.name, args, p.returncode, p.stdout[:200], p.stderr[:400]))
    return p.stdout


def verify(stage, ku, cc):
    driver = stage / 'bin/ku-stage5'
    for name, source in BAD.items():
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / 'main.ku').write_text(source, encoding='utf-8')
            for tool in (ku, driver):
                invoke(root, tool, 'check', 'main.ku', expected=1)
            invoke(root, driver, 'build', 'main.ku', '-o', 'denied', expected=1)
            if (root / 'denied').exists():
                raise AssertionError('published rejected program')
            print('rejected', name, flush=True)
    for name, (source, answer) in GOOD.items():
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            item = root / 'main.ku'
            item.write_text(source, encoding='utf-8')
            # Compare against Stage0 semantics independently. Its C backend
            # does not yet accept all legal comparisons of nominal unions.
            if invoke(root, ku, 'run', 'main.ku') != answer.encode():
                raise AssertionError((name, 'unexpected reference result'))
            if name != 'enum_union':
                invoke(root, ku, 'build', '--release', '--offline', 'main.ku', '-o', 'reference')
            invoke(root, driver, 'build', 'main.ku', '-o', 'candidate')
            invoke(root, driver, 'emit-c', 'main.ku', '-o', 'out')
            result = json.loads((root / 'out/link-plan.json').read_text())
            if not result.get('product_types'):
                raise AssertionError((name, 'unverified path'))
            provider = root / 'out/provider-0000'
            if sha256((provider / 'emitted.c').read_bytes()).hexdigest() != result['providers'][0]['c_sha256']:
                raise AssertionError('provider digest mismatch')
            flags = ['-std=c11', '-Wall', '-Wextra', '-Werror', '-pedantic-errors', '-O2',
                     '-I', root / 'out/include', '-fsanitize=address,undefined', '-fno-sanitize-recover=all']
            invoke(root, cc, *flags, provider / 'unit.c', '-o', 'sanitized')
            apps = ['candidate', 'sanitized']
            if name != 'enum_union':
                apps.append('reference')
            if name == 'continuation':
                (provider / 'poll.c').write_text(POLL)
                invoke(root, cc, *flags, provider / 'poll.c', '-o', 'poll')
                apps.append('poll')
            item.unlink()
            detached = root / '独立 运行'
            detached.mkdir()
            for app in apps:
                exe = (root / app).rename(detached / app)
                if invoke(detached, exe) != answer.encode():
                    raise AssertionError((name, app, 'result mismatch'))
            print('matched', name, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', required=True, type=Path)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    verify(args.stage.resolve(), args.ku.resolve(), args.cc)
