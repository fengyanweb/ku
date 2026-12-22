#!/usr/bin/env python3
"""Exercise record literals with moved fields, stable layouts, and failing writer cleanup."""
from argparse import ArgumentParser
from pathlib import Path
import json
import re
import shutil
import sys
import tempfile

sys.dont_write_bytecode=True
HERE=Path(__file__).resolve().parent
ROW='''struct Entry {
    title:str
    value:int
    enabled:bool
}
'''
OWNED='''fn Owned(title:str):str! {
    return json.encode(Entry{value:7,enabled:true,title:title})
}
'''
LOAN='''fn Packed(&s:str,i:int):str! {
    prefix = "" + ""
    meta = "[" + prefix.clone() + json.encode(Entry{enabled:false,title:s.clone(),value:i+1})? + "]"
    return ok(meta)
}
'''
PROBE=ROW+OWNED+LOAN+r'''fn main():null! {
    name = "雪" + "\n\""
    first = Owned(name.clone())?
    println(first)
    for i in 3 { println(Packed(name,i)?) }
    println(name.len())
    return ok(null)
}
'''
def line(i,flag):
    return json.dumps({'title':'雪\n"','enabled':flag,'value':i},sort_keys=True,
                      ensure_ascii=False,separators=(',',':'))
EXPECTED=('\n'.join([line(7,True)]+['['+line(i+1,False)+']' for i in range(3)]+['3',''])).encode()
STABLE='''fn Plain(&s:str):str! { return json.encode(s) }
fn List(&v:[str]):str! { return json.encode(v) }
fn Keep(&raw:str):str! {
    v=json.decode(raw.clone())?
    return json.stringify(v)
}
'''
BAD=[
    (OWNED.replace(':str! {',':bool! {'), 'linked_tail_result'),
    (OWNED.replace('return json.encode','json=1 return json.encode'), 'shadowed_linked_dependency'),
    (OWNED.replace('enabled:true,',''), 'missing_linked_literal_field'),
    (OWNED.replace('value:7','value:7,value:9'), 'invalid_linked_literal_field'),
    (OWNED.replace('value:7','value:false'), 'linked_literal_field_type'),
    (OWNED.replace('Owned(title','Owned(&title'), 'linked_view_escape'),
    (OWNED.replace('return json.encode','taken=title return json.encode'), 'unavailable_linked_binding'),
    ('fn json():int { return 1 }\n'+OWNED, 'undefined_linked_dependency'),
]
ALLOCATOR = r'''
#include "unit.c"
#undef malloc
#undef free
#undef calloc
#undef realloc
static int one(size_t deny, size_t length, bool large) {
    deny_at=0; attempts=0;
    uint8_t *p = test_malloc(length);
    assert(p && live==1);
    memset(p,'x',length);
    KuProjectionString title={p,length,length,KU_PROJECTION_STRING_OWNED};
    attempts=0; deny_at=deny;
    KuBootstrapResult_KuProjectionString row = @SYMBOL@(title);
    if (deny || large) {
        const char *code=large?"stringify_error":"out_of_memory";
        assert(!row.ok && !row.value.ptr && row.error.code.len==strlen(code));
        assert(!memcmp(row.error.code.ptr,code,row.error.code.len));
        ku_lj_error_drop(&row.error);
    } else {
        assert(row.ok && row.value.ptr && row.value.len>length && live==1);
        ku_projection_string_drop(&row.value);
    }
    assert(live==0);
    return (int)attempts;
}
int main(void) {
    int planned=one(0, 500, false);
    assert(planned > 0 && planned < 32);
    for (int i=1;i<=planned;++i) one((size_t)i,500,false);
    one(0,1000000,true);
    return 0;
}
'''

def abi(root, args, unit, run, require, strict, san):
    plan, code=unit
    symbol=json.loads(plan)['export']['symbol']
    require(re.fullmatch(r'[a-zA-Z_]\w*',symbol),symbol)
    # Instrument the unmodified generated owner provider and real writer.
    prefix=(args.tests/'verify_json_write.c').read_text()
    headers=prefix.split('typedef struct { uint8_t *ptr;',1)[0]
    start=prefix.index('static size_t attempts, deny_at, live;')
    counters=prefix[start:prefix.index('#include "linked_json.h"',start)]
    (root/'probe.c').write_text(headers+counters+ALLOCATOR.replace('@SYMBOL@',symbol))
    (root/'unit.c').write_bytes(code)
    for flags in ([[],san] if args.sanitize else [[]]):
        target=root/('owner-san' if flags else 'owner')
        run(root,args.cc,*strict,*flags,'-I',args.runtime,'probe.c','-o',target)
        run(root,target,seconds=10)


def main():
    p=ArgumentParser()
    p.add_argument('stage',type=Path)
    p.add_argument('--previous',required=True,type=Path)
    p.add_argument('--driver',type=Path)
    p.add_argument('--runtime',type=Path)
    p.add_argument('--ku',type=Path)
    p.add_argument('--tests',type=Path,default=HERE)
    p.add_argument('--core-only',action='store_true')
    p.add_argument('--sanitize',action='store_true')
    p.add_argument('--cc', default='clang')
    a=p.parse_args()
    if a.core_only and a.sanitize or not a.core_only and not a.ku:
        p.error('--ku required unless --core-only; --sanitize requires full validation')
    if not a.core_only and not a.runtime: a.runtime=a.stage/'bootstrap/stage5/runtime'
    for key in ('stage','previous','tests','driver','ku','runtime'):
        if getattr(a,key): setattr(a,key,getattr(a,key).resolve(strict=True))
    sys.path.insert(0,str(a.tests))
    from verify_int_iteration import emit
    from verify_finally_call import binaries, run
    from verify_bool_fields import require,sha,STRICT,SAN
    tool=a.stage/'bin/ku-bootstrap'
    require(__debug__ and sha(tool)!=sha(a.previous), 'need distinct tools and assertions')
    print('previous',sha(a.previous),'candidate',sha(tool),flush=True)
    with tempfile.TemporaryDirectory(prefix='ku-record-json-') as directory:
        root=Path(directory).resolve()
        (root/'modules.txt').write_text('main.ku\n')
        source=root/'main.ku'
        source.write_text(STABLE)
        for name in ('Plain','List','Keep'):
            require(emit(root,a.previous,name)==emit(root,tool,name),('old path changed',name))
        for text,why in BAD:
            source.write_text(ROW+text)
            emit(root,tool,'Owned',why)
        source.write_text(PROBE)
        for name in ('Owned','Packed'):
            emit(root,a.previous,name,'undefined_linked_dependency')
            unit=emit(root,tool,name)
            require(unit[1].count(b'ku_lj_json_encode(&view)')==1 and
                    b'#define KU_LJ_WRITE 1' in unit[1] and
                    b'#include "linked_json.h"' in unit[1],('missing writer',name))
            require(not json.loads(unit[0])['dependencies'], ('unexpected provider',name))
            if name=='Owned' and not a.core_only: abi(root,a,unit,run,require,STRICT,SAN)
        if a.driver:
            d=root/'driver'
            d.mkdir()
            shutil.copytree(a.driver/'src',d/'src')
            for f in ('ku.mod','ku.lock'): shutil.copyfile(a.driver/f,d/f)
            for f,name in [('strings_json','units'),('objects','CheckedMapUnits')]:
                entry='src/'+f+'.ku'
                (d/'modules.txt').write_bytes(run(d,a.stage/'bin/ku-graph',entry))
                emit(d,a.previous,name,'undefined_linked_dependency')
                plan,code=emit(d,tool,name)
                require(json.loads(plan)['export']['source_name']==name and b'ku_lj_json_encode(&view)' in code,
                        ('missing launcher projection',name))
                if not a.core_only:
                    (d/'provider.c').write_bytes(code)
                    run(d,a.cc,*STRICT,'-I',a.runtime,'-I',a.stage/'bootstrap/stage5/core/bootstrap/tools/compiler_driver','-c','provider.c','-o',f+'.o')
        if not a.core_only:
            require(run(root,a.ku,'run',source)==EXPECTED,'Stage0 output mismatch')
            binaries(root,a,PROBE,EXPECTED)
    print('PASS typed JSON record'+(' emission only' if a.core_only else ' runtime, cleanup, ABI and differential'))
if __name__=='__main__': main()
