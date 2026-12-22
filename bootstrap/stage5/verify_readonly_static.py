"""Readonly owner arguments. Exercise static literals, views and real temporary handoffs."""
import argparse
import json
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

from verify_finally_call import binaries, run
from verify_int_iteration import emit

PROGRAM = '''struct Detail { name:str }
fn Join(&left:str, &part:str, center:str, &end:str, width:int):str {
    return left.clone()+center+part.clone()+end.clone()+str(width)
}
fn Render(text:str, &left:str, &detail:Detail):str {
    end="!"
    line=text.replace("@",Join(left,detail.name,"雪",end,2))
    return line.replace("%",">"+Join(left,detail.name,"",end,3))
}
fn Match(left:str, right:str):bool {
    println("called")
    return left == right
}
fn Mixed(&s:str, skip:bool):bool {
    return skip || Match("雪",s.clone())
}
fn Dual(skip:bool):bool {
    return skip || Match("alpha","beta")
}
fn main():null! {
    item=Detail { name:"Y" }
    println(Render("@/%","X",item))
    println(Mixed("x",true))
    println(Mixed("雪",false))
    for i in 2 {
        if (Dual(i==1)) println(i)
    }
    return ok(null)
}
'''
OUTPUT='X雪Y!2/>XY!3\ntrue\ncalled\ntrue\ncalled\n1\n'.encode()
STABLE = '''fn Match(left:str, right:str):bool { return left == right }
fn View(&s:str):bool { return s != "missing" }
fn Old(&text:str, skip:bool):bool { return skip || Match(text.clone(),text.clone()) }
fn Borrow(skip:bool):bool { return skip || View("雪") }
fn Item(&s:str):bool { return s[0] == "雪" }
'''
BASE = '''fn Consume(value:str):bool { return value == "雪" }
'''
INVALID = [
    ('fn Test(text:str, skip:bool):bool { return skip || Consume(text) }','linked_view_move'),
    ('fn Test(&text:str, skip:bool):bool { return skip || Consume(text) }','owned_transfer_from_view'),
    ('fn Test(skip:bool):bool { return skip || Consume("雪"[0]) }','linked_view_move'),
    ('fn Test(skip:bool):bool { return skip || Consume(3) }','call_argument_type'),
]


def require(ok,info):
    if not ok: raise AssertionError(info)


def literal(s):
    data=s.encode()
    escaped=''.join(chr(92)+format(n,'03o') for n in data)
    return ('(KuProjectionString){(uint8_t*)"'+escaped+'", '+str(len(data))+'u, 0u, KU_PROJECTION_STRING_STATIC}').encode()


def reject(root,compiler,name,error):
    result=[]
    for mode in ('emit-unit-plan','emit-unit','emit-unit-pair'):
        child=subprocess.run([compiler,mode,'modules.txt',name],cwd=root,stdin=subprocess.DEVNULL,
                             timeout=30,capture_output=True)
        require(child.returncode==1 and not child.stdout and error.encode() in child.stderr,
                (name,error,mode,child.returncode,child.stdout[:50],child.stderr[:450]))
        result.append(child.stderr)
    return result


def linked(root,tool,name):
    plan,code=emit(root,tool,name)
    require(run(root,tool,'emit-unit-pair','modules.txt',name)==plan+code,'pair output drift '+name)
    return plan,code


def check(root,args):
    source=root/'main.ku'
    (root/'modules.txt').write_text('main.ku\n')
    tool=args.stage/'bin/ku-bootstrap'
    source.write_text(STABLE)
    for name in ('Old','Borrow','Item'):
        require(linked(root,args.previous,name)==linked(root,tool,name),('prior C/plan changed',name))
    for body,error in INVALID:
        source.write_text(BASE+body+'\n')
        previous=reject(root,args.previous,'Test',error)
        require(previous==reject(root,tool,'Test',error),('diagnostic changed',body))
    source.write_text(PROGRAM)
    for name,callee,values in [('Render','Join',['雪','']),('Mixed','Match',['雪']),('Dual','Match',['alpha','beta'])]:
        reject(root,args.previous,name,'linked_view_move')
        plan,code=linked(root,tool,name)
        symbols=[v['symbol'].encode() for v in json.loads(plan)['dependencies'] if v['source_name']==callee]
        require(len(symbols)==1,(name,'callee'))
        lines=[line for line in code.splitlines() if b'= '+symbols[0]+b'(' in line]
        require(len(lines)==(2 if name=='Render' else 1),(name,'invocations',lines))
        for value in values:
            require(sum(line.count(literal(value)) for line in lines)==1,(name,'literal lost',lines))
        require(b'KU_PROJECTION_STRING_STATIC} = (KuProjectionString){0}' not in code,
                (name,'illegal static handoff'))
        if name=='Mixed':
            # The value to the right of the literal is still an actual owner.
            slot=re.search(rb', (t[0-9]+)\);$',lines[0])
            require(slot and lines[0]+b'\n    '+slot[1]+b' = (KuProjectionString){0};\n' in code,
                    'dynamic temporary was not cleared immediately after the call')
    if not args.core_only:
        require(run(root,args.ku,'run',source)==OUTPUT,'interpreter result')
        target=root/'execution'
        target.mkdir()
        binaries(target,args,PROGRAM,OUTPUT)


def main():
    require(__debug__,'assertions must be enabled')
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('stage',type=Path)
    p.add_argument('--previous',required=True,type=Path)
    p.add_argument('--ku',type=Path)
    p.add_argument('--core-only',action='store_true')
    p.add_argument('--sanitize',action='store_true')
    p.add_argument('--cc',default='clang')
    opt=p.parse_args()
    if opt.core_only and opt.sanitize or not opt.core_only and not opt.ku:
        p.error('supply --ku for full checks; sanitizers need full validation')
    for k in ('stage','previous','ku'):
        if getattr(opt,k):setattr(opt,k,getattr(opt,k).resolve(strict=True))
    with TemporaryDirectory(prefix='ku-static-str-') as tmp:
        check(Path(tmp).resolve(),opt)
    print('PASS static owner parameters', 'emission only' if opt.core_only else 'full', 'sanitized', opt.sanitize)


if __name__=='__main__':main()
