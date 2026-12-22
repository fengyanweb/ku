"""Checked work counters and eager release of immediate string-array lengths."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory
from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM = '''fn Pieces(&name:str):[str] {
    println(name)
    items:[str]=[]
    if (name!="") items=items.push(name.clone())
    return items
}
fn Has(skip:bool,&s:str):bool {
    if (skip || Pieces(s).len()!=1) return false
    return true
}
fn Visit(&items:[int],pending:int):int! {
    size=pending
    used=0
    while (size>0) {
        used+=1
        if (used>items.len()) fail "input limit"
        size-=1
        if (used==1) size+=1
    }
    return ok(used)
}
fn main():null! {
    jobs=[2,4,6]
    println(Visit(jobs,2)?)
    println(Visit(jobs,0)?)
    if (Has(true,"skip")) fail "eager"
    if (!Has(false,"hello")) fail "length"
    if (Has(false,"")) fail "empty"
    println("done")
    return ok(null)
}
'''

def main():
    if not __debug__:
        raise SystemExit("assertions required")
    parser=argparse.ArgumentParser(description=__doc__)
    for key in ('stage','previous','ku'):
        parser.add_argument('--'+key if key!='stage' else key,type=Path,**({'required':True} if key!='stage' else {}))
    parser.add_argument('--cc',default='clang')
    parser.add_argument('--sanitize',action='store_true')
    args=parser.parse_args()
    for key in ('stage','previous','ku'):
        setattr(args,key,getattr(args,key).resolve(strict=True))
    compiler=args.stage/'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='checked-work-') as temp:
        root=Path(temp)
        (root/'modules.txt').write_text('main.ku\n')
        source=root/'main.ku'
        source.write_text(PROGRAM)
        emit(root,args.previous,'Visit','unsupported_linked_countdown')
        emit(root,args.previous,'Has','linked_readonly_call')
        emit(root,compiler,'Visit')
        _,code=emit(root,compiler,'Has')
        assert b'ku_linked_view_str_array_valid(' in code and b'ku_managed_source_drop(' in code
        for bad in ('used=0','used-=1','if (size==2) used=3'):
            source.write_text(PROGRAM.replace('size-=1','size-=1\n        '+bad))
            emit(root,compiler,'Visit','unsupported_linked_countdown')
        source.write_text(PROGRAM.replace('used+=1','used+=0'))
        emit(root,compiler,'Visit','unsupported_linked_countdown')
        ordinary=PROGRAM.replace('[str]','[int]').replace('items.push(name.clone())','items.push(1)')
        source.write_text(ordinary)
        assert emit(root,args.previous,'Has')==emit(root,compiler,'Has')
        binaries(root,args,PROGRAM,b'3\n0\nhello\n\ndone\n')
    print("immediate string-array length, short circuit and bounded revisits OK")
if __name__=="__main__":
    main()
