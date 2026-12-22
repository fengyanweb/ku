"""Array-bearing records stream through the existing writer; no heap of boxed elements."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse, json, shutil, sys
sys.dont_write_bytecode = True
from verify_bool_fields import require, STRICT
from verify_int_iteration import emit
from verify_finally_call import binaries, run
from verify_json_record import ROW, OWNED

DEFS='''struct Record {
    z:[str]
    alpha:[int]
    a:[bool]
    middle:str
}
fn Encode(z:[str], alpha:[int], a:[bool], note:str):str! {
    return json.encode(Record{alpha:alpha, z:z, middle:note, a:a})
}
'''
MAIN=r'''
fn main():null! {
    words:[str]=[]
    ids:[int]=[]
    bits:[bool]=[]
    println(Encode(words.clone(),ids.clone(),bits.clone(),"empty")?)
    words=words.push("星")
    words=words.push("\n")
    bits=bits.push(true)
    bits=bits.push(false)
    ids=ids.push(0-12)
    ids=ids.push(21)
    println(Encode(words,ids,bits,"test")?)
    return ok(null)
}
'''
def line(z,alpha,a,middle):
    return json.dumps(dict(z=z,alpha=alpha,a=a,middle=middle),sort_keys=True,ensure_ascii=False,separators=(',',':'))+'\n'

def main():
    p=argparse.ArgumentParser()
    p.add_argument('stage',type=Path)
    p.add_argument('--previous',type=Path,required=True)
    p.add_argument('--ku',type=Path,required=True)
    p.add_argument('--cc',default='/usr/bin/clang')
    p.add_argument('--driver',type=Path)
    p.add_argument('--sanitize',action='store_true')
    args=p.parse_args()
    args.stage=args.stage.resolve(strict=True)
    args.previous=args.previous.resolve(strict=True)
    args.ku=args.ku.resolve(strict=True)
    tool=args.stage/'bin/ku-bootstrap'
    with TemporaryDirectory() as folder:
        root=Path(folder).resolve()
        src=root/'main.ku'
        (root/'modules.txt').write_text('main.ku\n')
        src.write_text(ROW+OWNED)
        require(emit(root,args.previous,'Owned')==emit(root,tool,'Owned'),'scalar projection changed')
        src.write_text(DEFS)
        emit(root,args.previous,'Encode','linked_json_record_field')
        _,code=emit(root,tool,'Encode')
        require(code.count(b'for (size_t ix')==3 and b'ku_lj_json_write_value(' in code and b'malloc(' not in code,'array stream')
        print('projection and old scalar emit verified',flush=True)
        expected=(line([],[],[],'empty')+line(['星','\n'],[-12,21],[True,False],'test')).encode()
        src.write_text(DEFS+MAIN)
        require(run(root,args.ku,'run',src)==expected,'Stage0 mismatch')
        binaries(root,args,DEFS+MAIN,expected)
        print('Stage0 and native streaming agree',flush=True)
        if args.driver:
            d=root/'driver'
            d.mkdir()
            for name in ['ku.mod','ku.lock']:shutil.copyfile(args.driver/name,d/name)
            shutil.copytree(args.driver/'src',d/'src')
            for path,name in [('numeric_module','moduleUnit'),('products_values','Put')]:
                (d/'modules.txt').write_bytes(run(d,args.stage/'bin/ku-graph','src/'+path+'.ku'))
                emit(d,args.previous,name,'linked_json_record_field')
                _,code=emit(d,tool,name)
                (d/'provider.c').write_bytes(code)
                run(d,args.cc,*STRICT,'-I',args.stage/'bootstrap/stage5/runtime','-I',args.stage/'bootstrap/stage5/core/bootstrap/tools/compiler_driver','-c','provider.c','-o',path+'.o')
                print('checked real',name,flush=True)
if __name__=='__main__':main()
