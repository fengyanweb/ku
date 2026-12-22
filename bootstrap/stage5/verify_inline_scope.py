#!/usr/bin/env python3
"""Check parser boundaries and lexical writes. No application is built or launched."""
import argparse
from pathlib import Path
import subprocess
import tempfile

CALL = 'fn Use(cb:fn():int):int{return cb()}\n'
BASIC = CALL + 'fn Check(value:int):int{ return Use(fn():int{%s}) }\n'
IMMUTABLE = b"cannot assign to immutable parameter 'value'"
UNCHANGED = {
    'comment': 'fn Check(){println("fn(){}") /* x, fn(){} */ }',
    'function-type': 'fn Check(cb:fn():int):int{return cb()}',
    'named': 'fn Check(value:int):int{fn local():int{return value} return local()}',
    'assignment': 'fn Check(value:int):int{cb=fn():int{return value} return cb()}',
    'array-comma': 'fn Check(){a=[0,fn(){return 1}]}',
    'grouping': 'fn Check(){a=(fn(){return 1})}',
    'conditional': 'fn Check(){if(fn(){return true}){println(2)}}',
    'incomplete-call': 'fn Check(){foo(1,2+)}',
}
ACCEPT = {
    'captures': BASIC % 'return value',
    'local': BASIC % 'value:int=7; value+=1; return value',
    'shadow-in-loop': BASIC % 'for value in [1,2]{value+=1}; return value',
    'nested': BASIC % 'return Use(fn():int{return value})',
    'nested-shadow': BASIC % 'value:int=7; return Use(fn():int{value+=1;return value})',
    'sibling': CALL + 'fn Check(value:int):int{a=Use(fn():int{value:int=7;return value}) return Use(fn():int{return value})}',
    'new-formal': 'fn Apply(cb:fn(int):int):int{return cb(3)}\nfn Check(value:int):int{return Apply(fn(value:int):int{return value})}',
}
REJECT = {
    'write-own-parameter': 'fn Apply(cb:fn(int):int):int{return cb(3)}\nfn Check():int{return Apply(fn(value:int):int{value=1;return value})}',
    'write': BASIC % 'value=7; return value',
    'update': BASIC % 'value+=1; return value',
    'nested-write': BASIC % 'return Use(fn():int{value=7; return value})',
    'shadow-ended': BASIC % 'if(true){value:int=7;value+=1} value=4; return value',
    'sibling-write': CALL + 'fn Check(value:int):int{a=Use(fn():int{value:int=7;return value}) return Use(fn():int{value=7;return value})}',
    'condition': CALL + 'fn Check(value:int):int{if(Use(fn():int{value=3;return value})==1){return 1} return 0}',
}
CHECKS = [('check','module.ku'),('check-project','modules.txt')]
EMIT = [('emit-unit-plan','modules.txt','Check'),('emit-unit','modules.txt','Check')]


def run(tool, args, work):
    p = subprocess.run([tool,*args], cwd=work, stdin=subprocess.DEVNULL,
                       capture_output=True, timeout=30)
    if p.returncode not in (0,1) or (p.returncode and (p.stdout or not p.stderr)):
        raise RuntimeError((args,p.returncode,p.stderr[:200],p.stdout[:200]))
    return p.returncode, p.stdout, p.stderr


def verify(work, old, new):
    (work/'modules.txt').write_bytes(b'module.ku\n')
    failures = []
    for cases, checks in [(UNCHANGED, CHECKS), (ACCEPT, CHECKS), (REJECT, CHECKS + EMIT)]:
        for name, source in cases.items():
            (work/'module.ku').write_bytes(source.encode('utf8'))
            for args in checks:
                actual = run(new,args,work)
                if cases is UNCHANGED:
                    expected = run(old,args,work)
                    valid = actual == expected
                elif cases is ACCEPT:
                    valid = actual == (0,b'',b'')
                else:
                    valid = actual[0] == 1 and IMMUTABLE in actual[2] and b'|immutable_parameter|' in actual[2]
                if not valid:
                    failures.append((name,args[0],actual[0],actual[2][:320]))
    for row in failures:
        print('FAILED', *row)
    if failures:
        raise SystemExit(1)
    print('unchanged',len(UNCHANGED),'accepted',len(ACCEPT),'rejected',len(REJECT))


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('previous',type=Path,help='previous ku-bootstrap before inline-arguments')
    ap.add_argument('current',type=Path,help='new ku-bootstrap')
    opts = ap.parse_args()
    with tempfile.TemporaryDirectory(prefix='ku-callback-regression-') as folder:
        verify(Path(folder),opts.previous.resolve(strict=True),opts.current.resolve(strict=True))
