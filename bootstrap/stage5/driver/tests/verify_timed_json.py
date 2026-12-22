"""Typed, immediate asynchronous time.sleep and JSON. No timing score or service."""
import argparse
import json
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify_object_growth import run


RAW = ('{"copy":{"items":[1,true,null],"message":"中文😀"},"counter":8,'
       '"data":{"items":[1,true,null],"message":"中文😀"},"id":"rid"}\n').encode()

TWO = b'''import {json,time} from "std"
async fn pause(ms:int):int! {
    time.sleep(ms)?
    time.sleep(0)?
    return ok(2)
}
async fn main():null! {
    value=json.decode("3")?
    n=value.as_int()?
    extra=(await pause(n))?
    body=json.encode({sum:n+extra})?
    println(body)
    return ok(null)
}
'''

# Use the actual internal poll of the emitted application, with no live
# timers in the compiler. Manipulate the test frame only, never the clock.
POLL = r'''
#define main original_main
#include "unit.c"
#undef main
#include <assert.h>
static KuTimer waiting(void) {
    KuTimer timer={.frame={.fuel=16}};
    assert(ku_timer_poll(&timer,false,false)==KU_CLOSED_PENDING);
    assert(!timer.armed && timer.frame.depth==1);
    uint64_t before=ku_timer_now();
    assert(ku_timer_poll(&timer,false,false)==KU_CLOSED_PENDING);
    uint64_t after=ku_timer_now();
    assert(before!=UINT64_MAX && after!=UINT64_MAX && after>=before);
    assert(timer.armed && timer.frame.depth==1 && timer.frame.fuel==14);
    assert(timer.deadline>=before+KU_TEST_DELAY && timer.deadline<=after+KU_TEST_DELAY);
    assert(!ku_closed_take(&timer.frame));
    unsigned pc=timer.frame.pc;
    timer.deadline=UINT64_MAX-1;
    for(int i=0;i<5;++i) assert(ku_timer_poll(&timer,false,false)==KU_CLOSED_PENDING);
    assert(timer.frame.fuel==14 && timer.frame.pc==pc && timer.armed);
    return timer;
}
int main(void) {
    KuTimer t=waiting();
    assert(ku_timer_poll(&t,true,false)==KU_CLOSED_CANCELLED);
    assert(!t.armed && !t.deadline && !t.frame.pc && !t.frame.depth && !t.frame.fuel);
    assert(ku_timer_poll(&t,false,false)==KU_CLOSED_CANCELLED && !ku_closed_take(&t.frame));
    t=waiting();
    assert(ku_timer_poll(&t,false,true)==KU_CLOSED_EXPIRED);
    assert(!t.armed && !t.deadline && !t.frame.depth && !ku_closed_take(&t.frame));
    t=waiting();
    t.frame.fuel=0;
    t.deadline=0;
    assert(ku_timer_poll(&t,false,false)==KU_CLOSED_EXHAUSTED);
    assert(!t.armed && !t.frame.depth && !ku_closed_take(&t.frame));
    t=(KuTimer){.frame={.fuel=10}};
    assert(ku_timer_arm(&t,1,ku_n_i(-1))==KU_CLOSED_RETIRED);
    assert(t.domain && !strcmp(t.domain,"time") && t.code && !strcmp(t.code,"invalid_duration"));
    assert(!t.armed && !ku_closed_take(&t.frame));
    t=waiting();
    t.deadline=0;
    assert(ku_timer_poll(&t,false,false)==KU_CLOSED_PENDING);
    assert(!t.armed && !t.frame.depth);
    assert(ku_timer_poll(&t,false,false)==KU_CLOSED_READY);
    assert(ku_closed_take(&t.frame) && !ku_closed_take(&t.frame));
    assert(ku_timer_poll(&t,false,false)==KU_CLOSED_RETIRED);
    return 0;
}
'''


def cases(original):
    child = b'async fn child(ms:int):int! { time.sleep(ms)? return ok(7) }\n'
    parent = b'async fn main():null! { n=(await child(2))? println(n) return ok(null) }\n'
    module = b'import time from "std.time"\n'
    yield 'clock-only', module + child + parent, b'7\n', 1
    yield 'clock-prelude', child + parent, b'7\n', 1
    yield 'clock-named', b'import {time} from "std"\n' + child + parent, b'7\n', 1
    yield 'clock-main', module + b'async fn main():null! { time.sleep(1)? println("done") return ok(null) }', b'done\n', 1
    yield 'clock-error', module + child + parent.replace(b'child(2)', b'child(-1)'), b'', 1
    yield 'clock-shadow', module + child.replace(b'time.sleep', b'time=ms time.sleep') + parent, None, 0
    yield 'clock-unknown', module + child.replace(b'sleep', b'sleep_unknown') + parent, None, 0
    yield 'array-resume', original.replace(b'next=(await tick())?', b'letters=["A","B"].concat(["C"]) next=(await tick())? println(letters.last())'), b'C\n' + RAW, 1
    yield 'task_json', original, RAW, 1
    # The prelude exposes both namespaces. Importing either of them must
    # not hide the other, or change suspension and result semantics.
    body = original[original.index(b'async fn tick'):]
    for name, imports in [
        ('implicit-both', b''),
        ('implicit-clock', b'import json from "std.json"\n'),
        ('implicit-codec', module),
        ('named-clock', b'import {time} from "std"\n'),
        ('named-codec', b'import {json} from "std"\n'),
    ]:
        yield name, imports + body, RAW, 1
    prelude = module + child + parent.replace(b'println(n)', b'println(json.encode(n)?)')
    yield 'implicit-number', prelude, b'7\n', 1
    yield 'implicit-record', prelude.replace(b'encode(n)', b'encode({n:n})'), b'{"n":7}\n', 1
    yield 'implicit-shadow', prelude.replace(b'println(json.', b'json=n println(json.'), None, 0
    yield 'implicit-arity', prelude.replace(b'encode(n)', b'encode(n,2)'), None, 0
    yield 'implicit-unknown', prelude.replace(b'json.encode', b'other.encode'), None, 0
    yield 'implicit-shadow-clock', body.replace(b'time.sleep', b'time=1 time.sleep'), None, 0
    yield 'unused-clock', prelude.replace(b'time.sleep(ms)?', b''), None, 0
    yield 'unused-json', b'import json from "std.json"\n' + child + parent, None, 0
    yield 'unused-group-member', b'import {time,json} from "std"\n' + child + parent, None, 0
    yield 'one-eval', b'''import {json,time} from "std"
fn ms():int {println("start") return 1}
async fn main():null!{
    v=json.decode("1")?
    time.sleep(ms())?
    println(v.as_int()?)
    return ok(null)
}''', b'start\n1\n', 1
    yield 'two', TWO, b'{"sum":5}\n', 2
    yield 'negative', TWO.replace(b'pause(n)', b'pause(-1)'), b'', 2
    yield 'negative-resume', TWO.replace(b'time.sleep(0)', b'time.sleep(-1)'), b'', 2
    yield 'wrong-type', original.replace(b'time.sleep(2)', b'time.sleep(false)'), None, 0
    yield 'shadow', original.replace(b'time.sleep(2)', b'time=1 time.sleep(2)'), None, 0
    yield 'moved', original.replace(b'println(body)', b'println(decoded["data"]?)'), None, 0
    # A separately retained error result needs an error join not provided
    # by the closed clock. It must not behave as a root error on failure.
    yield 'delayed-result', original.replace(b'next=(await tick())?', b'pending=await tick() next=pending?'), None, 0


def check(root, ku, stage, cc, name, text, expected, count):
    entry = root / 'main.ku'
    entry.write_bytes(text)
    app = root / 'program'
    if expected is None:
        run(root, ku, 'check', entry, expected=int(name != 'delayed-result'))
        run(root, stage, 'check', entry, expected=1)
        run(root, stage, 'build', entry, '--cc', cc, '-o', app, expected=1)
        if app.exists():
            raise AssertionError((name, 'rejected program was published'))
        return
    negative = name in ('negative', 'negative-resume', 'clock-error')
    message = b'duration must be >= 0' if negative else None
    ref = run(root, ku, 'run', entry, expected=int(negative), contains=message)
    if ref != expected:
        raise AssertionError((name, 'Stage0 mismatch', ref, expected))
    run(root, stage, 'check', entry)
    run(root, stage, 'build', entry, '--cc', cc, '-o', app)
    out = root / 'out'
    run(root, stage, 'emit-c', entry, '-o', out)
    plan = json.loads((out / 'link-plan.json').read_bytes())
    if sum(row.get('shape') == '@timer' for row in plan['product_types']) != count:
        raise AssertionError((name, 'missing timer trace'))
    provider = out / 'provider-0000'
    strict = ['-std=c11', '-Wall', '-Wextra', '-Werror', '-pedantic-errors', '-O2',
              '-I', out / 'include', '-fsanitize=address,undefined', '-fno-sanitize-recover=all']
    sanitized = root / 'sanitized'
    run(root, cc, *strict, provider / 'unit.c', '-o', sanitized)
    apps = [app, sanitized]
    if name == 'task_json':
        for delay in [2, 61007]:
            tree = out
            if delay != 2:
                needle = b'time.sleep(2)'
                if text.count(needle) != 1:
                    raise AssertionError('changed timer fixture')
                entry.write_bytes(text.replace(needle, f'time.sleep({delay})'.encode()))
                run(root, ku, 'check', entry)
                tree = root / 'long-deadline'
                run(root, stage, 'emit-c', entry, '-o', tree)
            poll = tree / 'provider-0000' / 'poll.c'
            poll.write_text(f'#define KU_TEST_DELAY {delay}ULL\n' + POLL, encoding='utf-8')
            exe = root / f'poll-{delay}'
            run(root, cc, '-I', tree / 'include', *strict, poll, '-o', exe)
            apps.append(exe)
    entry.unlink()
    detached = root / '移动 目录'
    detached.mkdir()
    for exe in apps:
        exact = message + b'\n' if negative else b''
        got = run(detached, exe.rename(detached / exe.name), expected=int(negative), error=exact)
        if got != ref:
            raise AssertionError((name, exe.name, got, ref))


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--fixtures', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    fixture = (args.fixtures / 'examples/task_json.ku').read_bytes()
    for label, source, answer, timers in cases(fixture):
        with tempfile.TemporaryDirectory() as tmp:
            check(Path(tmp), args.ku.resolve(), args.stage.resolve() / 'bin/ku-stage5',
                  args.cc, label, source, answer, timers)
        print('matched' if answer is not None else 'rejected', label, flush=True)
