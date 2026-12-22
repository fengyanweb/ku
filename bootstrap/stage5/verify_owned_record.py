#!/usr/bin/env python3
"""The actual parameter owns fields; only its binding is immutable."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory
from verify_finally_call import run, binaries
from verify_int_iteration import emit

RECORD='struct Bag { text:str, count:int }\n'
CHANGE='''fn Write(b:Bag, extra:str):Bag! {
    b.text+="|"
    b.text+=extra
    b.count+=1
    return ok(b)
}
'''
PROGRAM=RECORD+CHANGE+'''fn main():null! {
    first=Bag{text:"left-"+"雪",count:40}
    next=Write(first,"一")?
    end=Write(next,"二")?
    println(end.text)
    println(end.count)
    return ok(null)
}
'''
BAD=[
    ('fn Wrong(&b:Bag):null! { b.text+="bad" return ok(null) }', 'linked_append_target'),
    ('fn Wrong(b:Bag):null! { b=Bag{text:"",count:0} return ok(null) }', 'immutable parameter'),
    ('fn Wrong(b:Bag):null! { b.text+=b.text return ok(null) }',''),
    ('fn Wrong(b:Bag):null! { saved=b b.text+="x" println(saved.text) return ok(null) }',''),
    ('fn Wrong(b:Bag):null! { b.count+="x" return ok(null) }','linked_binary_type'),
]
def main():
    p=argparse.ArgumentParser()
    p.add_argument('stage',type=Path)
    p.add_argument('--previous',type=Path,required=True)
    p.add_argument('--ku',type=Path,required=True)
    p.add_argument('--sanitize',action='store_true')
    p.add_argument('--cc',default='clang')
    args=p.parse_args()
    args.stage=args.stage.resolve(strict=True)
    args.previous=args.previous.resolve(strict=True)
    new=args.stage/'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='owned-parameter-') as tmp:
        root=Path(tmp).resolve()
        (root/'modules.txt').write_bytes(b'main.ku\n')
        file=root/'main.ku'
        file.write_text(PROGRAM)
        run(root,args.ku,'check',file)
        emit(root,args.previous,'Write','linked_append_target')
        plan, code=emit(root,new,'Write')
        assert code and plan and b'cleanup' in code
        for body,reason in BAD:
            file.write_text(RECORD+body+'\n')
            for mode in ('emit-unit-plan','emit-unit'):
                run(root,new,mode,'modules.txt','Wrong',rejected=reason)
        normal=PROGRAM.replace('Write(b:Bag,','Write(input:Bag,').replace('    b.text+="|"','    b=input\n    b.text+="|"')
        file.write_text(normal)
        assert emit(root,new,'Write')==emit(root,args.previous,'Write')
        binaries(root,args,PROGRAM,'left-雪|一|二\n42\n'.encode())
        print('Owned parameter return, append, transfer and 5 rejection cases verified.')
if __name__=='__main__':main()
