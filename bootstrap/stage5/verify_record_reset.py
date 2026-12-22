#!/usr/bin/env python3
"""Check local [Record] [] assignment and the real typed C drop path."""
import argparse
import json
import re
import sys
import tempfile
from pathlib import Path

sys.dont_write_bytecode=True
# Original nested source from verify_array_children.py, verbatim.
SOURCE = '''struct Leaf { ids:[str], name:str }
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
TYPES='''struct Child { label:str }
struct Page { entries:[Child] }
'''
INIT='''    first:[Child]=[]
    first=first.push(Child{label:"o"+"ne"})
    second:[Child]=[]
    second=second.push(Child{label:"t"+"wo"})
    pages:[Page]=[]
    pages=pages.push(Page{entries:first})
    pages=pages.push(Page{entries:second})
'''
WHERE='''fn Where(index:int):int {
    println("one index")
    return index
}
'''
def local(line):
    return TYPES+'fn main():null! {\n'+INIT+'    '+line+'\n    return ok(null)\n}\n'

LIVE=local('''pages[Where(0)].entries=[]
    println(pages[0].entries.len())
    println(pages[1].entries[0].label)
    for i in 2 {
        if (i>=0) pages[i].entries=[]
        println(pages[i].entries.len())
    }
    moved=pages
    println(moved.len())''').replace('fn main',WHERE+'fn main')
FAIL=local('pages[0].entries=[]\n    fail "after reset"').replace('fn main','fn Abort')+'''fn main():null! {
    try { Abort()? } catch(issue) { println(issue.message) }
    return ok(null)
}
'''
SNAPSHOT=TYPES+'''fn Reset(&pages:[Page]):[Page] {
    copy=pages.clone()
    copy[0].entries=[]
    copy[0].entries=[]
    return copy
}
fn main():null! { return ok(null) }
'''
BAD={
    'wrong-index':(local('pages[true].entries=[]'),'linked_index_type'),
    'moved':(local('gone=pages\n    pages[0].entries=[]'),'unavailable_linked_binding'),
    'reader':(local('fn pick(i:int):Page { return pages[i].clone() }\n    pages[0].entries=[]'),'linked_local_reader_capture_move'),
    'view':(TYPES+'fn main(&pages:[Page]):null! { pages[0].entries=[] return ok(null) }\n','linked_member_target'),
    'source-parameter':(TYPES+'fn main(pages:[Page]):null! { pages[0].entries=[] return ok(null) }\n','linked_member_empty_array'),
    'direct-record':(TYPES+'fn main():null! { page=Page{entries:[]} page.entries=[] return ok(null) }\n','linked_member_empty_array'),
    'string-array':('''struct Page { entries:[str] }
fn main():null! {
    rows:[Page]=[]
    rows=rows.push(Page{entries:["red"]})
    rows[0].entries=[]
    return ok(null)
}
''','linked_member_empty_array'),
    'alias':(local('pages[0].entries=pages[1].entries'),'linked_member_target'),
    'separate-source':(local('empty:[Child]=[]\n    pages[0].entries=empty'),'linked_member_target')
}

CALL=rb'    ku_linked_view_(KuStruct_(?:m\d+_)?\d+)_drop\(\(&\('
def drop(code,count):
    names=re.findall(CALL,code)
    assert len(names)==count and len(set(names))==1,('missing/duplicated reset',names,count)
    tag=names[0]
    signature=b'static void ku_linked_view_'+tag+b'_drop('
    assert code.count(signature)==1,('bad drop definition',tag)
    body=code.split(signature,1)[1].split(b'\n}',1)[0]
    assert b'(&array->data[i])' in body and b'free(array->data);' in body
    assert b'*array = (KuArray_'+tag+b'){0};' in body
    return tag.decode()

# Compile a caller of the actual emitted provider using a borrowed stack input.
# Track real pointer ownership, including when cloned memory fails partway through.
TRIAL=r'''
#include <stdlib.h>
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
static size_t live, attempts, fail;
static void *ptrs[16];
static uint8_t name[]={0x41,0,0x42};
static void *allocate(size_t bytes) {
    if (++attempts==fail) return NULL;
    void *p=malloc(bytes);
    assert(p && live<16);
    ptrs[live++]=p;
    return p;
}
static void release(void *p) {
    if (!p) return;
    size_t i=0;
    while (i<live && ptrs[i]!=p) ++i;
    assert(i<live);
    ptrs[i]=ptrs[--live];
    free(p);
}
#define malloc allocate
#define free release
#include "reset.c"
#undef malloc
#undef free
static void verify(void) {
    assert(!live && (!fail || attempts==fail));
    assert(name[0]==0x41 && name[1]==0 && name[2]==0x42);
}
int main(int argc,char **argv) {
    assert(argc==2);
    fail=(size_t)atoi(argv[1]);
    @CHILD@ row={{name,3,3,KU_PROJECTION_STRING_OWNED}};
    @CHILD@ entries[]={row,row};
    @PAGE@ page={{2,entries,2}};
    @ARRAY@ source={1,&page,1};
    assert(atexit(verify)==0);
    @ARRAY@ result=@CALL@(&source);
    assert(!fail && live==1 && attempts>=4 && attempts<=16);
    assert(result.len==1 && result.data!=&page && result.data==ptrs[0]);
    assert(!result.data[0].f0.data && !result.data[0].f0.len && !result.data[0].f0.capacity);
    assert(page.f0.len==2 && page.f0.data==entries && entries[0].f0.ptr==name);
    ku_linked_view_@PAGE@_drop(&result);
    printf("%zu\n",attempts);
    return 0;
}
'''
def trials(root,args,plan,code):
    from verify_bool_fields import STRICT,SAN
    from verify_finally_call import run
    exp=json.loads(plan)['export']
    child=drop(code,2)
    array=exp['signature']['result']['c_type']
    page=re.fullmatch(r'KuArray_(KuStruct_(?:m\d+_)?\d+)',array)
    symbol=exp['symbol']
    assert page and re.fullmatch(r'[a-zA-Z_]\w*',symbol)
    assert child!=page[1] and exp['source_name']=='Reset'
    (root/'reset.c').write_bytes(code)
    src=TRIAL.replace('@CHILD@',child).replace('@PAGE@',page[1]).replace('@ARRAY@',array).replace('@CALL@',symbol)
    (root/'faults.c').write_text(src)
    for flags in ([[],SAN] if args.sanitize else [[]]):
        out=root/('faults-san' if flags else 'faults')
        run(root,args.cc,*STRICT,*flags,'-I',args.stage/'bootstrap/stage5/runtime','faults.c','-o',out)
        total=int(run(root,out,'0',seconds=8))
        assert 4<=total<=16
        for n in range(1,total+1):
            run(root,out,str(n),rejected='out of memory',seconds=8)
        assert int(run(root,out,'0',seconds=8))==total
        print(out.name,'single outer allocation remains after two clears, all',total,'allocation faults unwind')

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('stage',type=Path)
    p.add_argument('--previous',type=Path,required=True)
    p.add_argument('--ku',type=Path)
    p.add_argument('--helpers',type=Path,default=Path(__file__).resolve().parent)
    p.add_argument('--cc',default='clang')
    p.add_argument('--sanitize',action='store_true')
    p.add_argument('--plans-only',action='store_true')
    a=p.parse_args()
    if not a.ku and not a.plans_only:
        p.error('need --ku for executable checks')
    a.stage=a.stage.resolve(strict=True)
    if a.ku:a.ku=a.ku.resolve(strict=True)
    new=a.stage/'bin/ku-bootstrap'
    old=a.previous.resolve(strict=True)
    sys.path.insert(0,str(a.helpers.resolve(strict=True)))
    from verify_int_iteration import emit
    from verify_finally_call import binaries
    from verify_bool_arrays import bounds
    import verify_empty_fields as empty
    import verify_growing_queue as growing
    import verify_projclone as flat
    with tempfile.TemporaryDirectory(prefix='ku-clear-records-') as td:
        root=Path(td)
        (root/'modules.txt').write_text('main.ku\n')
        source=root/'main.ku'
        for program,name in [(empty.PROGRAM,'main'),(empty.TRANSFER,'main'),(flat.PROGRAM,'Snapshot'),
                (growing.PROGRAM,'Records'),(growing.PROGRAM,'Walk'),(SOURCE,'Snapshot')]:
            source.write_text(program)
            assert emit(root,old,name)==emit(root,new,name),('old unit changed',name)
        print('unchanged scalar clear, member transfer, record and integer queues, snapshots',flush=True)
        for name,(body,reason) in {**empty.BAD,**{'record-'+k:v for k,v in BAD.items()}}.items():
            source.write_text(body)
            for producer in (old,new):
                try:
                    # ee64 rejects all record-array clears before reaching
                    # reader capture analysis. The new path must still reject
                    # the same source at the more precise ownership check.
                    expected='linked_member_empty_array' if name=='record-reader' and producer==old else reason
                    emit(root,producer,'main',expected)
                except Exception as e:
                    raise AssertionError((name,producer,reason)) from e
        print('prior and new rejections',len(empty.BAD)+len(BAD),flush=True)
        for body,name,count in [(SOURCE,'main',1),(LIVE,'main',2),(FAIL,'Abort',1),(SNAPSHOT,'Reset',2)]:
            source.write_text(body)
            emit(root,old,name,'linked_member_empty_array')
            plan,unit=emit(root,new,name)
            drop(unit,count)
            if name=='Reset' and not a.plans_only:
                trials(root,a,plan,unit)
        print('nested and guarded clears, typed drop deduplication and dispatch',flush=True)
        if a.plans_only:return
        for case,body,expected in [('nested',SOURCE,'42\n0\n0\n保留\n'.encode()),('twice',LIVE,b'one index\n0\ntwo\n0\n0\n2\n'),('failure',FAIL,b'after reset\n')]:
            folder=root/case
            folder.mkdir()
            binaries(folder,a,body,expected)
        for n,index in enumerate(('2','0-1')):
            bounds(a,root/('bounds-'+str(n)),local('pages['+index+'].entries=[]'))
        print('original nested array receiver, side-effectful index once, repeat, sibling, error and bounds')
if __name__=='__main__':
    main()
