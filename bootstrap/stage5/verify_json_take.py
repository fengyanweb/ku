#!/usr/bin/env python3
"""Owned JSON take: compare both call forms, moved slots and old lookups."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse
import re
import sys

SOURCE=r'''fn Tail(row:KuValue, key:str):KuValue! {
    return row.take(key)
}
fn Owned(row:KuValue):KuValue! {
    item=row.take("item")?
    return ok(item)
}
fn Check(&raw:str,tail:bool):null! {
    row=json.decode(raw.clone())?
    if (tail) {
        part=Tail(row,"it"+"em")?
        println(json.encode(part)?)
        return ok(null)
    }
    part=Owned(row)?
    println(json.encode(part)?)
    return ok(null)
}
fn Trial(&raw:str,tail:bool):null! {
    try { Check(raw,tail)? }
    catch(issue) {
        println(issue.domain)
        println(issue.code)
        println(issue.message)
    }
    return ok(null)
}
fn Batch(tail:bool):null! {
    Trial("{\"other\":\"drop\",\"item\":{\"value\":[null,7,\"中文\"]}}",tail)?
    Trial("{}",tail)?
    Trial("[]",tail)?
    Trial("{\"item\":null}",tail)?
    Trial("{\"item\":\"next\"}",tail)?
    return ok(null)
}
fn main():null! {
    Batch(false)?
    Batch(true)?
    return ok(null)
}
'''
EXPECTED=('{"value":[null,7,"中文"]}\nobject\nmissing_key\nmissing object key: item\n'
          'object\ntype_unsupported\nexpected object value\nnull\n"next"\n').encode()*2

PROJECTOR='''struct Entry { literal:str }
struct Table { pool:[Entry] }
fn Get(&s:Table, key:int, decoded:KuValue, wrapped:bool):KuValue! {
    if (wrapped) return decoded.take(s.pool[key].literal.clone())
    return ok(decoded[s.pool[key].literal.clone()]?)
}
fn main():null! { return ok(null) }
'''
UNSUPPORTED=[
    ('fn Step(&row:KuValue):KuValue! {return row.take("item")}', 'shadowed_linked_dependency'),
    ('fn Step(row:KuValue):KuValue! {return row.take(1)}', 'linked_json_input'),
    ('fn Step(row:KuValue):KuValue! {part=row.take("item")? return row.take("other")}', 'unavailable_linked_binding'),
    ('fn Lookup():str! {return ok("key")} fn Step(row:KuValue):KuValue! {return row.take(Lookup()?)}', 'shadowed_linked_dependency'),
]
def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku',type=Path)
    parser.add_argument('--helpers',type=Path,default=Path(__file__).resolve().parent)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--cc',default='clang')
    parser.add_argument('--sanitize',action='store_true')
    parser.add_argument('--plans-only',action='store_true')
    args=parser.parse_args()
    if not args.plans_only and not args.ku:
        parser.error('--ku is required unless --plans-only')
    args.stage=args.stage.resolve(strict=True)
    args.previous=args.previous.resolve(strict=True)
    if args.ku:args.ku=args.ku.resolve(strict=True)
    sys.path.insert(0,str(args.helpers.resolve(strict=True)))
    from verify_int_iteration import emit
    from verify_finally_call import binaries
    from verify_json_child import PROGRAM as STABLE
    stage=args.stage/'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-json-take-') as d:
        root=Path(d)
        (root/'modules.txt').write_text('main.ku\n')
        src=root/'main.ku'
        src.write_text(STABLE)
        assert emit(root,stage,'Check')==emit(root,args.previous,'Check'),'ordinary index changed'
        for body,name in ((SOURCE,'Tail'),(SOURCE,'Owned'),(PROJECTOR,'Get')):
            src.write_text(body)
            emit(root,args.previous,name,'shadowed_linked_dependency')
            plan,unit=emit(root,stage,name)
            assert plan and b'KuLJResult_kuvalue' in unit
            hit=re.search(rb'ku_lj_value_move\((take[0-9]+)_found\)',unit)
            assert hit and unit.count(hit[0])==1,(name,'missing transfer')
            assert b'ku_lj_object_get('+hit[1]+b'.as.o' in unit
            assert b': ku_lj_value_get_result('+hit[1]+b',' in unit
            cleanup=unit.index(b'ku_lj_value_drop(&'+hit[1]+b');',hit.end())
            dispatch=re.search(rb'if \(!dependency\d+\.ok\)|result.ok = dependency\d+\.ok;',unit[hit.end():])
            assert dispatch and cleanup<hit.end()+dispatch.start(),(name,'dispatch before cleanup')
        for body,reason in UNSUPPORTED:
            src.write_text(body+'\nfn main():null! {return ok(null)}\n')
            emit(root,stage,'Step',reason)
        print('explicit JSON transfer, static field key, old lookup, invalid receiver/key, use after move')
        if not args.plans_only:
            binaries(root,args,SOURCE,EXPECTED)
            print('Stage 0 vs Stage5: subtree escapes, null, absent, wrong tag, recovery')
if __name__=='__main__':
    main()
