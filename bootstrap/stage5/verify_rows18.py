#!/usr/bin/env python3
"""Nested [int] and [str] rows: preserve the original two reproductions."""
import argparse
import hashlib
import json
import re
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

sys.dont_write_bytecode = True
# SOURCE from gap17/integer-child-repro.py, verbatim.
INTEGER = '''struct Leaf { ids:[int], name:str }
struct Group { left:[Leaf], right:[Leaf] }
struct Document { groups:[Group] }
fn Snapshot(&documents:[Document]):[Document] { return documents.clone() }
fn main():null! {
    leaves:[Leaf]=[]
    leaves=leaves.push(Leaf{ids:[16,42],name:"保"+"留"})
    sections:[Group]=[]
    sections=sections.push(Group{left:leaves,right:[]})
    docs:[Document]=[]
    docs=docs.push(Document{groups:sections})
    copy=Snapshot(docs)
    println(copy[0].groups[0].left[0].ids[1])
    println(copy[0].groups[0].right.len())
    copy[0].groups=[]
    println(copy[0].groups.len())
    println(docs[0].groups[0].left[0].name)
    return ok(null)
}
'''
# SOURCE from gap17/verify_array_children.py, verbatim.
STRINGS = '''struct Leaf { ids:[str], name:str }
struct Group { left:[Leaf], right:[Leaf] }
struct Document { groups:[Group] }
fn Snapshot(&documents:[Document]):[Document] { return documents.clone() }
fn main():null! {
    leaves:[Leaf]=[]
    leaves=leaves.push(Leaf{ids:["16","42"],name:"保"+"留"})
    sections:[Group]=[]
    sections=sections.push(Group{left:leaves,right:[]})
    docs:[Document]=[]
    docs=docs.push(Document{groups:sections})
    copy=Snapshot(docs)
    println(copy[0].groups[0].left[0].ids[1])
    println(copy[0].groups[0].right.len())
    copy[0].groups=[]
    println(copy[0].groups.len())
    println(docs[0].groups[0].left[0].name)
    return ok(null)
}
'''
EXPECTED='42\n0\n0\n保留\n'.encode()
CALL=rb'(ku_linked_element_\d+_clone_element)\('
TYPE=rb'KuStruct_(?:m\d+_)?\d+'
RESET=rb'    ku_linked_view_('+TYPE+rb')_drop\(\(&\('


def digest(path):
    h=hashlib.sha256()
    with path.open("rb") as fp:
        for chunk in iter(lambda:fp.read(65536),b""):
            h.update(chunk)
    return h.hexdigest()


def ownership(code, message):
    definitions=re.findall(rb'static bool '+CALL+rb'const ('+TYPE+rb') \*source',code)
    names=[name for name,ty in definitions]
    types=[ty for name,ty in definitions]
    assert len(set(names))==len(names)==len(set(types))==3,(message,definitions)
    assert set(names)==set(re.findall(CALL,code)),message
    for name in names:
        assert code.index(name)==code.index(b'static bool '+name)+len(b'static bool '),message
    return types


def destructor(code, member):
    assert re.findall(RESET,code)==[member],('wrong or repeated reset',member)
    header=b'static void ku_linked_view_'+member+b'_drop('
    assert code.count(header)==1,('drop definition',member)
    body=code.split(header,1)[1].split(b'\n}',1)[0]
    order=[body.index(tok) for tok in (b'ku_drop_'+member+b'(&array->data[i]);',b'free(array->data);',
            b'*array = (KuArray_'+member+b'){0};')]
    assert order==sorted(order),('drop order',body)


def main():
    if not __debug__:
        raise SystemExit('Assertions are required')
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage',type=Path)
    parser.add_argument('--previous',type=Path,required=True,help='ee64a8e4 or byte-equivalent ku-bootstrap')
    parser.add_argument('--helpers',type=Path,default=Path(__file__).resolve().parent)
    parser.add_argument('--ku',type=Path,required=True)
    parser.add_argument('--cc',default='clang')
    parser.add_argument('--sanitize',action='store_true',default=True,help='always on')
    args=parser.parse_args()
    for opt in ('stage','previous','ku','helpers'):
        setattr(args,opt,getattr(args,opt).resolve(strict=True))
    sys.path.insert(0,str(args.helpers))
    from verify_int_iteration import emit
    from verify_finally_call import binaries
    from verify_projclone import PROGRAM as FLAT, NEGATIVE
    from verify_empty_fields import PROGRAM as SCALARS
    from verify_growing_queue import PROGRAM as QUEUE
    new=args.stage/'bin/ku-bootstrap'
    old=args.previous
    assert digest(old)!=digest(new), 'same producer'
    with TemporaryDirectory(prefix='ku-check-rows-') as tmp:
        work=Path(tmp).resolve()
        source=work/'main.ku'
        (work/'modules.txt').write_text('main.ku\n')
        for body,entry in [(FLAT,'Snapshot'),(SCALARS,'main'),(QUEUE,'Records'),(QUEUE,'Walk')]:
            source.write_text(body)
            assert emit(work,old,entry)==emit(work,new,entry),('old C or plan changed',entry)
        for name,(body,reason) in NEGATIVE.items():
            source.write_text(body)
            emit(work,new,name,reason)
        print('unchanged approved units and retained negative cases',flush=True)
        for tag,body in [('integer',INTEGER),('string',STRINGS)]:
            case=work/tag
            case.mkdir()
            (case/'modules.txt').write_text('main.ku\n')
            src=case/'main.ku'
            src.write_text(body)
            fingerprint=hashlib.sha256(src.read_bytes()).hexdigest()
            print(tag,fingerprint,flush=True)
            # ee64a8e4 already emits the string-field descendants. Only the
            # integer graph fails at Snapshot. Both reject the final reset.
            emit(case,old,'main','linked_member_empty_array')
            if tag=='integer':
                emit(case,old,'Snapshot','unsupported_linked_array_clone')
            else:
                assert emit(case,old,'Snapshot')==emit(case,new,'Snapshot'), 'string snapshot changed'
            plan,unit=emit(case,new,'Snapshot')
            assert json.loads(plan)['export']['source_name']=='Snapshot'
            types=ownership(unit,tag)
            assert len(re.findall(rb'ku_linked_element_\d+_clone_records_\d+\(const KuArrayInt \*source',unit))==int(tag=='integer')
            plan,entry=emit(case,new,'main')
            assert json.loads(plan)['export']['source_name']=='main'
            destructor(entry,types[1])
            assert src.read_bytes()==body.encode()
            binaries(case,args,body,EXPECTED)
            assert hashlib.sha256((case/'detached-source.txt').read_bytes()).hexdigest()==fingerprint
            units=[]
            for wrapper in sorted((case/'c').glob('provider-*/unit.c')):
                assert b'#include "emitted.c"' in wrapper.read_bytes(),wrapper
                units.append((wrapper.parent/'emitted.c').read_bytes())
            snapshots=[part for part in units if re.search(rb'static bool '+CALL,part)]
            resets=[part for part in units if re.search(RESET,part)]
            assert len(snapshots)==len(resets)==1,('expected emitted snapshot and drop',tag)
            actual=ownership(snapshots[0],tag)
            destructor(resets[0],actual[1])
            print(tag,'Rust O2, standalone Ku and strict ASan/UBSan match',flush=True)
            # Additional malformed variants, separate from the two frozen inputs.
            for prefix,access,reason in [
                ('gone=copy\n    ','copy[0].groups=[]','unavailable_linked_binding'),
                ('','copy[false].groups=[]','linked_index_type'),
                ('','copy[0].groups=docs[0].groups','linked_member_target'),
            ]:
                changed=body.replace('copy[0].groups=[]',prefix+access)
                assert changed!=body
                src.write_text(changed)
                emit(case,new,'main',reason)
            print(tag,'moved owner, invalid index and borrowed alias rejected',flush=True)


if __name__=='__main__':
    main()
