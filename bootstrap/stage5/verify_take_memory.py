#!/usr/bin/env python3
"""Test actual emitted Ku providers, never synthetic replacement implementations."""
import argparse
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
from verify_json_take import SOURCE

DRIVER=r'''
int main(void) {
    for (int mode=0;mode<6;++mode) {
        KuLJResult_kuvalue value=ku_lj_json_parse(literal(
            mode==1 || mode==2 ? "{\"other\":\"drop\"}" :
            mode==3 ? "[\"wrong\"]" : mode==4 ? "{\"item\":null}" :
            "{\"item\":{\"name\":\"nested\",\"xs\":[true,null]},\"other\":\"drop\"}"));
        assert(value.ok);
        KuLJObject *original=NULL;
        if (mode==0 || mode==5) {
            KuLJValue *child=ku_lj_object_get(value.value.as.o,literal("item"));
            assert(child && child->tag==KU_LJ_OBJECT);
            original=child->as.o;
        }
        attempts=0;
        deny_at=mode==1?0:1;
        @CARRIER@ answer=@SYMBOL@(ku_lj_value_move(&value.value)@KEY@);
        deny_at=0;
        assert(value.value.tag==KU_LJ_NULL);
        if (mode==0 || mode==5) {
            assert(answer.ok && attempts==0 && answer.value.tag==KU_LJ_OBJECT);
            assert(answer.value.as.o==original);
            KuLJValue *name=ku_lj_object_get(answer.value.as.o,literal("name"));
            assert(name && name->tag==KU_LJ_STR && ku_lj_string_equal(name->as.s,literal("nested")));
        } else if (mode==4) {
            assert(answer.ok && answer.value.tag==KU_LJ_NULL && attempts==0);
        } else {
            assert(!answer.ok && answer.value.tag==KU_LJ_NULL);
            if (mode==1) {
                error_is(&answer.error,"object","missing_key","missing object key: item");
            } else if (mode==2) {
                assert(attempts==1);
                check_oom(&answer.error);
            } else {
                assert(attempts==0);
                error_is(&answer.error,"object","type_unsupported","expected object value");
            }
        }
        ku_lj_value_drop(&answer.value);
        ku_lj_value_drop(&value.value);
        assert(live==0);
    }
    return 0;
}
'''

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage',type=Path)
    parser.add_argument('--helpers',type=Path,default=Path(__file__).resolve().parent)
    parser.add_argument('--cc',default='clang')
    parser.add_argument('--sanitize',action='store_true')
    args=parser.parse_args()
    helpers=args.helpers.resolve(strict=True)
    sys.path.insert(0,str(helpers))
    from verify_checked_json_result import unit
    from verify_finally_call import run
    from verify_int_iteration import emit
    stage=args.stage.resolve(strict=True)
    text=(helpers/'verify_json_index.c').read_text()
    prefix=text[:text.index('typedef struct { uint8_t *ptr;')]
    prefix+=text[text.index('static size_t attempts, deny_at, live;'):text.index('#include "linked_json.h"')]
    suffix=text[text.index('#undef malloc'):text.index('static void bounds(')]
    with TemporaryDirectory(prefix='ku-json-take-failure-') as d:
        root=Path(d)
        (root/'modules.txt').write_text('main.ku\n')
        (root/'main.ku').write_text(SOURCE)
        for name in ('Owned','Tail'):
            plan,code=emit(root,stage/'bin/ku-bootstrap',name)
            carrier,symbol=unit(plan,code,name)
            main=DRIVER.replace('@CARRIER@',carrier).replace('@SYMBOL@',symbol)
            main=main.replace('@KEY@',',literal("item")' if name=='Tail' else '')
            c=root/(name+'.c')
            c.write_bytes(prefix.encode()+code+b'\n'+(suffix+main).encode())
            flags=['-std=c11','-O2','-pedantic-errors','-Wall','-Wextra','-Werror']
            for mode in ('strict','asan') if args.sanitize else ('strict',):
                opts=[] if mode=='strict' else ['-fsanitize=address,undefined','-fno-sanitize-recover=all']
                exe=root/(name+'-'+mode)
                run(root,args.cc,*flags,*opts,'-I',stage/'bootstrap/stage5/runtime',c,'-o',exe)
                run(root,exe,seconds=10)
                print(name,mode,'single transfer and exact pointer, no new allocations on hit, correct errors and no live allocations')
if __name__=='__main__':
    main()
