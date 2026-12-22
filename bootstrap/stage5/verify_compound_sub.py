"""Differential checks for int compound subtraction. No project-specific syntax."""
import argparse
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from verify_finally_call import binaries, run
from verify_int_iteration import emit

PROGRAM='''struct Box { count:int title:str }
fn Change(n:int):int! {
    box=Box{count:n,title:"unchanged"}
    box.count-=2
    value=box.count
    value-=box.count-3
    box.count-=value
    println(box.title)
    return ok(box.count)
}
fn main():null! {
    println(Change(10)?)
    println(Change(1)?)
    return ok(null)
}
'''
BORROWED='''struct Box { count:int }
fn Change(&box:Box):null! {
    box.count-=1
    return ok(null)
}
'''

def main():
    if not __debug__:
        raise SystemExit("assertions required")
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage',type=Path)
    parser.add_argument('--previous',type=Path,required=True)
    parser.add_argument('--ku',type=Path,required=True)
    parser.add_argument('--cc',default='clang')
    parser.add_argument('--sanitize',action='store_true')
    args=parser.parse_args()
    for key in ('stage','previous','ku'):
        setattr(args,key,getattr(args,key).resolve(strict=True))
    compiler=args.stage/'bin/ku-bootstrap'
    driver=args.stage/'bin/ku-stage5'
    with TemporaryDirectory(prefix='compound-sub-') as temp:
        root=Path(temp)
        (root/'modules.txt').write_text('main.ku\n')
        source=root/'main.ku'
        ordinary=PROGRAM.replace('-=','+=')
        source.write_text(ordinary)
        assert emit(root,args.previous,'Change')==emit(root,compiler,'Change')
        source.write_text(PROGRAM)
        emit(root,args.previous,'Change','unsupported_linked_statement')
        _,c=emit(root,compiler,'Change')
        assert c.count(b'ku_guard_try_sub(')>=4
        for bad,error in [
            (BORROWED,'linked_append_target'),
            (PROGRAM.replace('box.count-=2','box.title-="wrong"'),'linked_binary_type'),
            (PROGRAM.replace('box.count-=2','box.count-=true'),'linked_binary_type'),
        ]:
            source.write_text(bad)
            emit(root,compiler,'Change',error)
            r=subprocess.run([args.ku,'check',source],cwd=root,capture_output=True,timeout=12)
            assert r.returncode==1 and r.stderr
        binaries(root,args,PROGRAM,b'unchanged\n5\nunchanged\n-4\n')
    with TemporaryDirectory(prefix='sub-underflow-') as temp:
        root=Path(temp)
        source=root/'main.ku'
        source.write_text(PROGRAM.replace('Change(10)','Change(-9223372036854775807)'))
        run(root,args.ku,'build','--offline','--release',source,'-o',root/'reference')
        run(root,driver,'build',source,'--cc',args.cc,'-o',root/'linked')
        for name in ['reference','linked']:
            run(root, root/name, rejected='integer overflow',seconds=8)
    print('local and owned field subtraction, underflow, three rejections and prior addition OK')

if __name__=='__main__':
    main()
