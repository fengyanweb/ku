#!/usr/bin/env python3
"""Check string stores, by-value shift, old emission, loan and failure cleanup."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
sys.dont_write_bytecode = True

STABLE = '''fn Scalar():null! {
    ids:[int]=[1,2]
    used:[bool]=[true,false]
    ids[0]=ids[1]+1
    used[0]=used[1]
    println(ids[0])
    println(used[0])
    return ok(null)
}
fn Text(&items:[str]):str { return items[0].clone() }
'''
PROBE = '''fn Right(&s:str):str {
    println("rhs")
    return s.clone()
}
fn Index(i:int):int { println("index") return i }
fn Blocked():str! {
    println("blocked")
    fail "stop"
}
fn Store(words:[str], pos:int, &replacement:str):null! {
    words[pos]=replacement.clone()
    return ok(null)
}
fn Shift(values:[int], base:int):[int] {
    for i in values.len() { values[i]=values[i]+base }
    return values
}
fn Flags(flags:[bool]):null! {
    flags[1]=flags[0]
    println(flags[1])
    return ok(null)
}
fn main():null! {
    head = "old" + "-cc"
    words = [head]
    words=words.push("old" + "-cpp")
    next = "雪" + "C"
    words[Index(0)] = Right(next)
    words[1] = words[0].clone()
    println(words[1].clone())
    words[0]="static"
    println(words[0].clone())
    for i in 3 { words[0]=next.clone() }
    try {
        words[Index(0)] = Blocked()?
    } catch (issue) {
        println(issue.message)
    }
    println(words[0].clone())
    println(next)
    Store(words,0,next)?
    ids:[int]=[1,2]
    shifted=Shift(ids,8)
    println(shifted[1])
    flags:[bool]=[true,false]
    Flags(flags)?
    return ok(null)
}
'''
EXPECTED='rhs\nindex\n雪C\nstatic\nblocked\nstop\n雪C\n雪C\n10\ntrue\n'.encode()
BAD=[
    ('&words:[str]', 'words[0]="x"', 'linked_index_target'),
    ('&ids:[int]', 'ids[0]=1', 'linked_index_target'),
    ('&bits:[bool]', 'bits[0]=false', 'linked_index_target'),
    ('words:[str],&s:str', 'words[0]=s', 'linked_view_escape'),
    ('words:[str]', 'words[0]=words[1]', 'linked_view_escape'),
    ('words:[str]', 'words[0]=7', 'linked_index_value'),
    ('ids:[int]', 'ids[0]="x"', 'linked_index_value'),
    ('bits:[bool]', 'bits[0]=0', 'linked_index_value'),
    ('words:[str]', 'words[false]="x"', 'linked_index_type'),
    ('words:[str]', 'moved=words words[0]="x"', 'unavailable_linked_binding'),
    ('words:[str],s:str','moved=s words[0]=s','unavailable_linked_binding'),
    ('words:[str],s:str','words[Position(s)]=s','unavailable_linked_binding'),
    ('words:[str]','words[0]=Consume(words)','unavailable_linked_binding'),
    ('','FIXED:[str]=["x"] FIXED[0]="y"', 'linked_immutable_binding'),
]
HELPERS='''fn Position(&s:str):int { return s.len() }
fn Consume(words:[str]):str { return words[0].clone() }
'''
HARNESS=r'''
static uint8_t replacement[]={0,65,66};
static void verify(void) {
    assert(calls==expected && live==0);
    assert(replacement[0]==0 && replacement[1]==65 && replacement[2]==66);
}
int main(int argc,char **argv) {
    assert(argc==2 && !atexit(verify));
    int mode=atoi(argv[1]);
    KuProjectionString *cell=allocate(sizeof(*cell));
    uint8_t *old=allocate(1);
    *old=45;
    *cell=(KuProjectionString){old,1,1,KU_PROJECTION_STRING_OWNED};
    KuGuardStringArray words={1,cell,1};
    KuProjectionString value={replacement,3,3,KU_PROJECTION_STRING_OWNED};
    int64_t index=0;
    if(mode==1) index=-1;
    if(mode==2) index=1;
    if(mode==3) index=INT64_MAX;
    if(mode==4) index=INT64_MIN;
    if(mode==5) deny=3;
    expected=3;
    KuBootstrapResultNull result=@FN@(words,index,&value);
    assert(!mode && result.ok);
    return 0;
}
'''


def faults(work,args,unit,base,require,run,strict,san):
    plan,code=unit
    symbol=json.loads(plan)['export']['symbol']
    require(re.fullmatch(r'[A-Za-z_]\w*',symbol),symbol)
    prefix=base.split('static uint8_t left[]',1)[0]
    require('#include "snapshot.c"' in prefix and 'int main(' not in prefix,'counter prefix changed')
    (work/'snapshot.c').write_bytes(code)
    (work/'probe.c').write_text(prefix+HARNESS.replace('@FN@',symbol))
    for flags in ([[],san] if args.sanitize else [[]]):
        exe=work/('store-san' if flags else 'store')
        run(work,args.cc,*strict,*flags,'probe.c','-o',exe)
        for i,offset in enumerate([None,-1,1,2**63-1,-2**63,None]):
            result=subprocess.run([exe,str(i)],cwd=work,input=b'',capture_output=True,timeout=8)
            expected=b''
            if i==5: expected=b'out of memory\n'
            elif i: expected=f'array/index_out_of_bounds: index {offset} out of bounds for length 1\n'.encode()
            require((result.returncode,result.stdout,result.stderr)==(int(i!=0),b'',expected),
                    ('store cleanup',flags,i,result.returncode,result.stdout[:125],result.stderr[:256]))


def launcher(work,args,tool,emit,run,require,sha,strict):
    local=work/'driver'
    local.mkdir()
    shutil.copytree(args.driver/'src',local/'src')
    for item in ('ku.mod','ku.lock'): shutil.copyfile(args.driver/item,local/item)
    for entry,fn,needle in [('src/products_imports.ku','shift','ids[i]=ids[i]+base'),
                            ('src/link.ku','Compile','objects[0] = cxx.clone()')]:
        require(needle in (local/entry).read_text(),'launcher source changed: '+entry)
        (local/'modules.txt').write_bytes(run(local,args.stage/'bin/ku-graph',entry))
        emit(local,args.previous,fn,'linked_index_target')
        plan,code=emit(local,tool,fn)
        require(json.loads(plan)['export']['source_name']==fn and b'index_failed = true' in code,entry)
        if fn=='Compile':
            require(b'ku_projection_string_drop(&(&' in code, ('missing slot destructor',fn))
        if not args.core_only:
            (local/'provider.c').write_bytes(code)
            run(local,args.cc,*strict,'-I',args.runtime,'-I',args.stage/'bootstrap/stage5/core/bootstrap/tools/compiler_driver','-c','provider.c','-o',fn+'.o')
        require(sha(local/entry)==sha(args.driver/entry),'entry identity')
        print('launcher',entry,fn,sha(local/entry),flush=True)


def main():
    p=argparse.ArgumentParser()
    p.add_argument('stage',type=Path)
    p.add_argument('--previous',type=Path,required=True)
    p.add_argument('--ku',type=Path)
    p.add_argument('--driver',type=Path)
    p.add_argument('--tests',type=Path,default=Path(__file__).resolve().parent)
    p.add_argument('--runtime',type=Path)
    p.add_argument('--core-only',action='store_true')
    p.add_argument('--cc',default='clang')
    p.add_argument('--sanitize',action='store_true')
    args=p.parse_args()
    if args.core_only and args.sanitize or not args.core_only and not args.ku:
        p.error('--ku required unless --core-only; --sanitize requires full validation')
    if not args.core_only and not args.runtime: args.runtime=args.stage/'bootstrap/stage5/runtime'
    for key in ('stage','previous','ku','driver','tests','runtime'):
        if getattr(args,key): setattr(args,key,getattr(args,key).resolve(strict=True))
    sys.path.insert(0,str(args.tests))
    from verify_finally_call import run,binaries
    from verify_int_iteration import emit
    from verify_bool_arrays import bounds
    from verify_bool_fields import sha,require,STRICT,SAN
    from verify_mixed_clone import FAULTS
    tool=args.stage/'bin/ku-bootstrap'
    require(__debug__ and sha(tool)!=sha(args.previous),'need distinct tools and assertions')
    print('previous',sha(args.previous),'candidate',sha(tool),flush=True)
    with tempfile.TemporaryDirectory(prefix='ku-indexstr-') as folder:
        root=Path(folder).resolve()
        (root/'modules.txt').write_text('main.ku\n')
        source=root/'main.ku'
        source.write_text(STABLE)
        for fn in ('Scalar','Text'):
            require(emit(root,args.previous,fn)==emit(root,tool,fn),('old emission changed',fn))
        for params,statement,reason in BAD:
            source.write_text(HELPERS+'fn Bad('+params+'):null! { '+statement+' return ok(null) }\n')
            emit(root,tool,'Bad',reason)
        source.write_text(PROBE)
        for fn in ('Store','Shift','Flags','main'):
            emit(root,args.previous,fn,'linked_index_target')
            unit=emit(root,tool,fn)
            require(b'index_failed = true' in unit[1],('missing bounds check',fn))
            if fn=='Store':
                code=unit[1]
                before=code.index(b' = ku_linked_clone_string(') if b' = ku_linked_clone_string(' in code else code.index(b'if (!ku_linked_clone_string(')
                guard=code.index(b'index_failed = true',before)
                drop=code.index(b'ku_projection_string_drop(&(&',guard)
                replace=code.index(b' = stored',drop)
                clear=code.index(b' = (KuProjectionString){0};',replace)
                require(before<guard<drop<replace<clear,'incorrect replacement order')
                if not args.core_only: faults(root,args,unit,FAULTS,require,run,STRICT,SAN)
        if args.driver: launcher(root,args,tool,emit,run,require,sha,STRICT)
        if not args.core_only:
            require(run(root,args.ku,'run',source)==EXPECTED,'Stage0 mismatch')
            binaries(root,args,PROBE,EXPECTED)
            for i,offset in enumerate(('0-1','1','9223372036854775807')):
                text='fn main():null! { words:[str]=["old"] words['+offset+']="n"+"ew" return ok(null) }\n'
                bounds(args,root/('bound-'+str(i)),text)
    print('PASS indexstr16'+(' emission only' if args.core_only else ' ABI, lifetime, bounds, Stage0 parity'))

if __name__=='__main__': main()
