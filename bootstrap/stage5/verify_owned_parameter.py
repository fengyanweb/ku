"""Real and synthetic field writes must own their parameter, including error edges."""
from pathlib import Path
import argparse, shutil, sys, tempfile
sys.dont_write_bytecode = True
from verify_bool_fields import STRICT
from verify_int_iteration import emit
from verify_finally_call import binaries, run

ROW = 'struct Row { label:str, n:int }\n'
BODY = '''fn Rename(row:Row, label:str):Row {
    row.label = label
    row.n = row.n+1
    return row
}
'''
EXAMPLE = ROW+BODY+'''fn main():null! {
    old=Row{label:"雪",n:3}
    current=Rename(old.clone(),"新")
    println(old.label)
    println(current.label)
    println(current.n)
    return ok(null)
}
'''
BAD = [('fn Ref(&row:Row):null! { row.label="wrong" return ok(null) }','linked_member_target'),
       ('fn Ref(row:Row):null! { row.n="wrong" return ok(null) }', 'linked_member_rebind_type')]

def main():
    p=argparse.ArgumentParser()
    p.add_argument('stage',type=Path)
    p.add_argument('--previous',required=True,type=Path)
    p.add_argument('--ku',required=True,type=Path)
    p.add_argument('--driver',type=Path)
    p.add_argument('--cc',default='clang')
    p.add_argument('--sanitize',action='store_true')
    args=p.parse_args()
    args.stage=args.stage.resolve(strict=True)
    tool=args.stage/'bin/ku-bootstrap'
    with tempfile.TemporaryDirectory() as temp:
        root=Path(temp).resolve()
        (root/'modules.txt').write_text('main.ku\n')
        src=root/'main.ku'
        src.write_text(ROW+BODY)
        emit(root,args.previous.resolve(),'Rename','linked_member_target')
        emit(root,tool,'Rename')
        for program,why in BAD:
            src.write_text(ROW+program+'\n')
            emit(root,tool,'Ref',why)
        binaries(root,args,EXAMPLE,'雪\n新\n4\n'.encode())
        print('verified owned parameter, replacement, original survives, invalid receivers rejected',flush=True)
        if args.driver:
            base=root/'driver'
            base.mkdir()
            for name in ('ku.mod','ku.lock'):
                shutil.copyfile(args.driver/name,base/name)
            shutil.copytree(args.driver/'src',base/'src')
            for stem,name in [('products_imports','qualify'),('products_values','Leaf'),('products_values','Bind')]:
                (base/'modules.txt').write_bytes(run(base,args.stage/'bin/ku-graph','src/'+stem+'.ku'))
                emit(base,args.previous.resolve(),name,'linked_member_target')
                _,code=emit(base,tool,name)
                (base/'output.c').write_bytes(code)
                run(base,args.cc,*STRICT,'-I',args.stage/'bootstrap/stage5/runtime','-I',
                    args.stage/'bootstrap/stage5/core/bootstrap/tools/compiler_driver','-c','output.c','-o',name+'.o')
                print('checked',name,flush=True)
if __name__=='__main__':main()
