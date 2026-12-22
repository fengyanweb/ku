#!/usr/bin/env python3
"""Check plain string returns nested in readonly calls, under both emission protocols."""
import argparse
import json
from pathlib import Path
import re
import shutil
import sys
import tempfile

sys.dont_write_bytecode = True

PROBE = '''fn IsTag(&s:str):bool { return s.starts_with("A") }
fn Make(&text:str):str {
    println("make")
    return text.clone() + "!"
}
fn Move(text:str):str { return text }
fn Consume(text:str):bool { return text == "A!" }
fn Test(&s:str, skip:bool):bool {
    return skip || IsTag(Make(s))
}
fn Double(&s:str):bool {
    return s != "" && Consume(Move(Make(s)))
}
fn main():null! {
    s = "A" + ""
    println(Test(s,true))
    println(Test(s,false))
    for i in 3 {
        if (i != 1 && Double(s)) println(i)
    }
    println(s)
    return ok(null)
}
'''
EXPECTED = b'true\nmake\ntrue\nmake\n0\nmake\n2\nA\n'
STABLE = '''fn Can(&s:str):bool { return s != "" }
fn Read(&s:str, skip:bool):bool { return skip || Can(s) }
fn Copy(&s:str):str { return s.clone() }
fn Test(&s:str):str { return Copy(s) }
fn Make(i:int):[int] { values:[int]=[i] return values }
fn Size(i:int):int { return Make(i).len() }
'''
BAD = [
    ('''fn Own(s:str):str { return s }
fn Test(s:str, skip:bool):bool { return skip || IsTag(Own(s)) }''', 'linked_view_move'),
    ('''fn Own(s:str):str { return s }
fn Test(&s:str):bool { return false || IsTag(Own(s)) }''', 'owned_transfer_from_view'),
    ('''fn Own(values:[int]):str { return "ok" }
fn Test(values:[int]):bool { return false || IsTag(Own(values)) }''', 'linked_readonly_call'),
    ('''fn Many(&s:str):[int] { x:[int]=[] return x }
fn Test(&s:str):bool { return false || IsTag(Many(s)) }''', 'linked_readonly_call'),
    ('''fn Test(s:str):bool { copy=s return false || IsTag(Make(s)) }''', 'unavailable_linked_binding'),
]

def verify(args, work, emit, binaries, run, require, strict):
    stage, previous = args.stage, args.previous
    new = stage/'bin/ku-bootstrap'
    source = work/'main.ku'
    (work/'modules.txt').write_text('main.ku\n')
    source.write_text(STABLE)
    for name in ('Read', 'Test', 'Size'):
        require(emit(work, previous, name)==emit(work, new, name), ('changed output',name))
    for case, why in BAD:
        source.write_text(PROBE.split('fn Move(')[0]+case+'\n')
        emit(work, new, 'Test', why)
    source.write_text(PROBE)
    for name in ('Test','Double'):
        emit(work, previous, name, 'linked_readonly_call')
        plan, code = emit(work, new, name)
        make = [item['symbol'] for item in json.loads(plan)['dependencies'] if item['source_name']=='Make']
        require(len(make)==1, ('lost producer dependency',name,plan))
        invocation = re.findall(rb'ku_projection_string_drop\(&t([0-9]+)\);\s*t\1 = '+re.escape(make[0].encode())+rb'\(', code)
        require(len(invocation)==1, ('missing or repeated producer',name))
    if args.driver:
        d=work/'driver'
        d.mkdir()
        shutil.copytree(args.driver/'src',d/'src')
        for file in ('ku.mod','ku.lock'):
            shutil.copyfile(args.driver/file,d/file)
        entry='src/interop_emit.ku'
        require('unsignedRange(IntegerRange(sig.result))' in (d/entry).read_text(), 'launcher changed')
        (d/'modules.txt').write_bytes(run(d, stage/'bin/ku-graph',entry))
        emit(d, previous, 'callCode','linked_readonly_call')
        plan, code = emit(d, new, 'callCode')
        names = {v['source_name'] for v in json.loads(plan)['dependencies']}
        require({'IntegerRange','unsignedRange'}<=names, ('lost dependencies',names))
        if not args.core_only:
            (d/'callcode.c').write_bytes(code)
            run(d,args.cc,*strict,'-I',stage/'bootstrap/stage5/runtime','-I',stage/'bootstrap/stage5/core/bootstrap/tools/compiler_driver','-c','callcode.c','-o','callcode.o')
    if not args.core_only:
        require(run(work,args.ku,'run',source)==EXPECTED, 'Stage0 mismatch')
        binaries(work,args,PROBE,EXPECTED)


def main():
    p = argparse.ArgumentParser()
    p.add_argument('stage',type=Path)
    p.add_argument('--previous',required=True,type=Path)
    p.add_argument('--tests',type=Path,default=Path(__file__).resolve().parent)
    p.add_argument('--driver',type=Path)
    p.add_argument('--core-only',action='store_true')
    p.add_argument('--ku',type=Path)
    p.add_argument('--cc',default='clang')
    p.add_argument('--sanitize',action='store_true')
    args=p.parse_args()
    if args.core_only and args.sanitize or not args.core_only and not args.ku:
        p.error('--ku required unless --core-only; --sanitize requires full validation')
    for key in ('stage','previous','tests','driver','ku'):
        if getattr(args,key): setattr(args,key,getattr(args,key).resolve(strict=True))
    sys.path.insert(0,str(args.tests))
    from verify_int_iteration import emit
    from verify_finally_call import binaries,run
    from verify_bool_fields import require,sha,STRICT
    tool=args.stage/'bin/ku-bootstrap'
    require(__debug__ and sha(tool)!=sha(args.previous),'need distinct production tools with assertions')
    print('previous',sha(args.previous),'candidate',sha(tool),flush=True)
    with tempfile.TemporaryDirectory(prefix='ku-read-str-') as folder:
        verify(args,Path(folder).resolve(),emit,binaries,run,require,STRICT)
    print('PASS readonly temporary str' + (' emission only' if args.core_only else ' checked native comparison'))

if __name__=='__main__': main()
