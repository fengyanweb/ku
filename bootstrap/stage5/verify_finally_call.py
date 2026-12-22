#!/usr/bin/env python3
"""Test checked cleanup without reentering its handler. Run on isolated compiler copies."""
import argparse
import json
from pathlib import Path
import re
import subprocess as sp
import tempfile


REPRO = '''fn use(&work: str): null! { println(work) return ok(null) }
fn clean(work: str, level: int): null! { println(work) println(level) return ok(null) }
fn Test(): null! {
    work = "wo" + "rk"
    try { use(work)? } finally { clean(work, 0)? }
    return ok(null)
}
fn main(): null! { Test()? return ok(null) }
'''
PROGRAM = '''fn Read(bad: bool): str! {
    if (bad) { fail { domain: "test", code: "body", message: "body-" + "error" } }
    return ok("saved-" + "value")
}
fn Close(name: str, bad: bool): null! {
    println(name)
    if (bad) { fail { domain: "test", code: "final", message: "cleanup-" + "error" } }
    return ok(null)
}
fn Trial(bad: bool, replaced: bool): str! {
    owner = "finish-" + "once"
    try { value = Read(bad)?; return ok(value) }
    finally { Close(owner, replaced)?; Close("done", false)? }
}
fn CatchTrial(bad: bool): str! {
    try { value = Read(true)?; return ok(value) }
    catch (issue) { println(issue.code); return ok("recovered-" + "value") }
    finally { Close("after-catch", bad)? }
}
fn Observe(bad: bool, replaced: bool): null! {
    try { println(Trial(bad, replaced)?); return ok(null) }
    catch(issue) { println(issue.code); println(issue.message); return ok(null) }
}
fn ObserveCatch(replaced: bool): null! {
    try { println(CatchTrial(replaced)?); return ok(null) }
    catch(issue) { println(issue.code); println(issue.message); return ok(null) }
}
fn main(): null! {
    Observe(false, false)?
    Observe(true, false)?
    Observe(false, true)?
    Observe(true, true)?
    ObserveCatch(false)?
    ObserveCatch(true)?
    return ok(null)
}
'''
EXPECTED = (b'finish-once\ndone\nsaved-value\nfinish-once\ndone\nbody\nbody-error\n'
            b'finish-once\nfinal\ncleanup-error\nfinish-once\nfinal\ncleanup-error\n'
            b'body\nafter-catch\nrecovered-value\nbody\nafter-catch\nfinal\ncleanup-error\n')
INVALID = {
    'nested-output': ('try { return ok("x") } finally { println(Probe(false)?) }', 'unsupported_linked_finally_cleanup'),
    'cleanup-return': ('try { return ok("x") } finally { return ok("y") }', 'unsupported_linked_finally_cleanup'),
    'checked-then-output': ('try { return ok("x") } finally { Close("x", false)?; println(Probe(false)?) }',
                            'unsupported_linked_finally_cleanup'),
    'wrong-arity': ('try { return ok("x") } finally { Close("x")? }', 'call_arity'),
    'moved': ('try { println(text) } finally { Close(text, false)? } println(text) return ok("x")',
              'unavailable_linked_binding'),
    'protected-move': ('try { return ok(text) } finally { Close("x", false)? }', 'linked_control_move'),
}


def run(cwd, *argv, rejected=None, seconds=90):
    r = sp.run(argv, stdin=sp.DEVNULL, cwd=cwd, capture_output=True, timeout=seconds)
    if rejected is not None:
        if r.returncode == 1 and not r.stdout and rejected.encode() in r.stderr:
            return
    elif r.returncode == 0 and not r.stderr:
        return r.stdout
    raise AssertionError((argv, r.returncode, rejected, r.stdout[:128], r.stderr[:400]))


def units(cwd, core, source, fn, rejection=None):
    (cwd / 'main.ku').write_text(source, encoding='utf-8')
    (cwd / 'modules.txt').write_text('main.ku\n', encoding='utf-8')
    plan = run(cwd, core, 'emit-unit-plan', 'modules.txt', fn, rejected=rejection)
    code = run(cwd, core, 'emit-unit', 'modules.txt', fn, rejected=rejection)
    if rejection is not None:
        return
    assert json.loads(plan)['mode'] == 'linked-null'
    # Primary error branches before join may enter its handler exactly once.
    # A cleanup error must now transfer its carrier out and jump to cleanup.
    region = re.split(rb'finally[0-9]+_run:;', code)
    assert len(region) == 2, (fn, 'missing join')
    tail = region[1]
    assert b'_handler;' not in tail and b'result.error = dependency' in tail and b'goto cleanup;' in tail, fn


def binaries(cwd, args, source, expected):
    entry = cwd/'main.ku'
    entry.write_text(source, encoding='utf-8')
    driver = args.stage / 'bin/ku-stage5'
    detached = cwd/'detached'
    detached.mkdir()
    reference = detached/'reference'
    linked = detached/'linked'
    run(cwd, args.ku, 'build', '--offline', '--release', entry, '-o', reference)
    run(cwd, driver, 'check', entry)
    run(cwd, driver, 'build', entry, '--cc', args.cc, '-o', linked)
    paths = [reference,linked]
    if args.sanitize:
        emit = cwd/'c'
        run(cwd,driver,'emit-c',entry,'-o',emit)
        target=detached/'sanitized'
        run(cwd,args.cc,'-std=c11','-O2','-pedantic-errors','-Wall','-Wextra','-Werror',
            '-fsanitize=address,undefined','-fno-sanitize-recover=all',
            '-I',emit/'include',*sorted(emit.glob('provider-*/unit.c')),'-o',target)
        paths.append(target)
    entry.rename(cwd/'detached-source.txt')
    for path in paths:
        actual = run(detached,path,seconds=8)
        assert actual==expected, (path,actual,expected)


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('core',type=Path)
    p.add_argument('--previous',type=Path,help='previous ku-bootstrap')
    p.add_argument('--stage',type=Path,help='new stage root including bin/ku-stage5')
    p.add_argument('--ku',type=Path,help='Rust stage0 for differential validation')
    p.add_argument('--cc',default='cc')
    p.add_argument('--sanitize',action='store_true')
    opts=p.parse_args()
    if bool(opts.stage)!=bool(opts.ku) or (opts.sanitize and not opts.stage):
        p.error('provide --stage and --ku together for binary checks')
    for arg in ('core','previous','stage','ku'):
        if getattr(opts,arg):
            setattr(opts,arg,getattr(opts,arg).resolve(strict=True))
    with tempfile.TemporaryDirectory(prefix='ku-finally-call-') as private:
        root=Path(private)
        if opts.previous:
            units(root,opts.previous,REPRO,'Test','unsupported_linked_finally_cleanup')
            print('previous rejection reproduced',flush=True)
        for fn,src in [('Test',REPRO),('Trial',PROGRAM),('CatchTrial',PROGRAM)]:
            units(root,opts.core,src,fn)
            print(fn,'emitted',flush=True)
        prefix=('fn Probe(read: bool): str! { return ok("probe") }\n'
                'fn Close(name:str,bad:bool):null!{return ok(null)}\nfn Bad(read:bool,text:str):str!{\n')
        for key,(body,reason) in INVALID.items():
            units(root,opts.core,prefix+body+'\n}\n','Bad',reason)
            print(key,'rejected',flush=True)
        if opts.stage:
            for name,src,out in [('single',REPRO,b'work\nwork\n0\n'),('combined',PROGRAM,EXPECTED)]:
                here=root/name
                here.mkdir()
                binaries(here,opts,src,out)
                print(name,'ran',flush=True)


if __name__=='__main__':
    main()
