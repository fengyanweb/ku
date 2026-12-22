"""A checked disjunction of projections is evaluated at every iteration."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory
from verify_finally_call import binaries
from verify_int_iteration import emit
from verify_clipped_constant import OLD

SOURCE = '''struct Item { label:str next:int }
fn Walk(&rows:[Item],start:int):int! {
    i=start
    taken=0
    while (rows[i].label=="enter" || rows[i].label=="via") {
        if (taken>=8) fail "cycle"
        taken+=1
        i=rows[i].next
    }
    return ok(taken)
}
fn main():null! {
    a=Item{label:"enter",next:2}
    b=Item{label:"stop",next:1}
    c=Item{label:"via",next:1}
    items=[a,b,c]
    println(Walk(items,0)?)
    println(Walk(items,1)?)
    println(Walk(items,2)?)
    return ok(null)
}
'''

def main():
    if not __debug__:
        raise SystemExit('requires assertions')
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
    with TemporaryDirectory(prefix='field-loop-') as temp:
        root=Path(temp)
        (root/'modules.txt').write_text('main.ku\n')
        source=root/'main.ku'
        source.write_text(OLD)
        assert emit(root,compiler,'Scan')==emit(root,args.previous,'Scan')
        source.write_text(SOURCE)
        emit(root,args.previous,'Walk','unsupported_linked_loop')
        emit(root,compiler,'Walk')
        source.write_text(SOURCE.replace('label=="via"','missing=="via"'))
        emit(root,compiler,'Walk','linked_unknown_field')
        binaries(root,args,SOURCE,b'2\n0\n1\n')
    with TemporaryDirectory(prefix='field-lazy-') as temp:
        # On the first iteration i == 0. Evaluating the RHS here would
        # perform an invalid negative index. The next iteration must read it.
        lazy=SOURCE.replace('rows[i].label=="via"','rows[i-1].label=="other"')
        binaries(Path(temp),args,lazy,b'1\n0\n0\n')
    print('old loop unchanged, field projections, lazy index, unknown field and exit OK')

if __name__=='__main__':
    main()
