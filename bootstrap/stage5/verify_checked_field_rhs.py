"""Differential checks for field comparisons with checked right operands. No project-specific syntax."""
import argparse
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM="""struct Pair { count:int title:str }
fn Title(count:int):str! {
    if (count < 0) fail "negative"
    return ok("entry")
}
fn Count(count:int):int! {
    if (count < 0) fail "negative"
    return ok(count)
}
fn Change(n:int):int! {
    pair=Pair{count:n,title:"entry"}
    if (pair.count<0 || pair.title!=Title(pair.count)?) return ok(0)
    if (pair.count==Count(n)?) return ok(n)
    return ok(-1)
}
fn main():null! {
    println(Change(10)?)
    println(Change(-2)?)
    return ok(null)
}
"""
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
    with TemporaryDirectory(prefix='field-rhs-') as temp:
        root=Path(temp)
        (root/'modules.txt').write_text('main.ku\n')
        source=root/'main.ku'
        ordinary=PROGRAM.replace('Title(pair.count)?','"entry"').replace('Count(n)?','n')
        source.write_text(ordinary)
        assert emit(root,args.previous,'Change')==emit(root,compiler,'Change')
        source.write_text(PROGRAM)
        emit(root,args.previous,'Change','unsupported_linked_read')
        emit(root,compiler,'Change')
        for bad in (PROGRAM.replace('Title(pair.count)?','Count(pair.count)?'),
                    PROGRAM.replace('Count(n)?','Title(n)?')):
            source.write_text(bad)
            for cmd in ([compiler,'emit-unit','modules.txt','Change'], [args.ku,'check',source]):
                result=subprocess.run(cmd,cwd=root,capture_output=True,timeout=12)
                assert result.returncode==1 and result.stderr, (cmd,result)
        binaries(root,args,PROGRAM,b'10\n0\n')
    print("checked field equality, lazy disjunction, two rejections and readonly comparison OK")

if __name__=="__main__":
    main()
