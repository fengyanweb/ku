#!/usr/bin/env python3
"""Differential checks of bounded, checked conversions in readonly predicates."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory
from verify_int_iteration import emit
from verify_finally_call import binaries,run

INTEGER='''fn Locate(raw:str):int! {
    for i in 32 {
        if (str(i)==raw) return ok(i)
    }
    fail "not an index"
}
fn main():null! {
    println(Locate("21")?)
    println(Locate("0")?)
    if (str(true)=="true" && str(-7)=="-7") println(7)
    return ok(null)
}
'''
JSON='''fn Count(&value:str):int { return value.byte_len() }
fn Query(raw:str):null! {
    v=json.decode(raw)?
    if (Count(json.encode(v)?)==Count(raw)) println(raw)
    println(v["x"]?.as_int()?)
    return ok(null)
}
fn main():null! {
    Query("{\\"x\\":10}")?
    return ok(null)
}
'''
STABLE='''fn Compare(&a:str,&b:str):bool { return a.contains(b) && a.starts_with(b) }
'''
def main():
    p=argparse.ArgumentParser()
    p.add_argument('stage',type=Path)
    p.add_argument('--previous',type=Path,required=True)
    p.add_argument('--ku',type=Path,required=True)
    p.add_argument('--sanitize',action='store_true')
    p.add_argument('--cc',default='clang')
    opts=p.parse_args()
    for key in ('stage','ku','previous'):
        setattr(opts,key,getattr(opts,key).resolve(strict=True))
    new=opts.stage/'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='read-calls-') as tmp:
        root=Path(tmp).resolve()
        m=root/'main.ku'
        (root/'modules.txt').write_text('main.ku\n')
        m.write_text(STABLE)
        assert emit(root,new,'Compare')==emit(root,opts.previous,'Compare')
        for name,program,previous,expected in [
            ('Locate',INTEGER,'undefined_linked_dependency',b'21\n0\n7\n'),
            ('Query',JSON,'unsupported_linked_read',b'{"x":10}\n10\n')]:
            m.write_text(program)
            emit(root,opts.previous,name,previous)
            plan,code=emit(root,new,name)
            assert b'ku_projection_string_drop(&t' in code
            app=root/name
            app.mkdir()
            binaries(app,opts,program,expected)
            print('checked',name)
        for name,source in [
                ('Bad','fn Bad(raw:str):bool { return str(raw,0)==raw }'),
                ('Bad','fn Bad(raw:str):bool { str=1 return str(2)==raw }'),
                ('Bad','fn Bad(raw:str):bool { return str(missing)==raw }'),
                ('Bad','fn Bad(&v:KuValue):bool { return json.encode(v)?=="x" }')]:
            m.write_text(source+'\n')
            for mode in ('emit-unit-plan','emit-unit'):
                run(root,new,mode,'modules.txt',name,rejected='error|')
        print('stable predicates identical and 4 invalid programs rejected')
if __name__=='__main__':
    main()
