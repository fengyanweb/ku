"""A checked index runs once after the value, never consuming the old element on failure."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse,sys
sys.dont_write_bytecode = True
from verify_finally_call import binaries
from verify_int_iteration import emit
from verify_bool_fields import require

GOOD='''fn Position(ready:bool):int! {
    println("position")
    if (!ready) fail "no position"
    return ok(0)
}
fn New(&item:str):str {
    println("value")
    return item.clone()
}
fn main():null! {
    words:[str]=["start"]
    text="替"+"换"
    try {
        words[Position(false)?]=New(text)
    } catch (err) {
        println(err.message)
    }
    println(words[0].clone())
    words[Position(true)?]=New(text)
    println(words[0].clone())
    return ok(null)
}
'''
BAD='''fn Take(items:[str]):int! {
    return ok(items.len()-1)
}
fn main():null! {
    words:[str]=["start"]
    words[Take(words)?]="wrong"
    return ok(null)
}
'''
NON_INT='''fn Pos():bool! { return ok(false) }
fn main():null! {
    items:[int]=[1,2]
    items[Pos()?]=1
    return ok(null)
}
'''
def main():
    p=argparse.ArgumentParser()
    p.add_argument('stage',type=Path)
    p.add_argument('--previous',required=True,type=Path)
    p.add_argument('--ku',required=True,type=Path)
    p.add_argument('--cc',default='clang')
    p.add_argument('--driver',type=Path)
    p.add_argument('--sanitize',action='store_true')
    a=p.parse_args()
    a.stage=a.stage.resolve(strict=True)
    tool=a.stage/'bin/ku-bootstrap'
    with TemporaryDirectory() as td:
        base=Path(td)
        (base/'modules.txt').write_text('main.ku\n')
        src=base/'main.ku'
        for text,reason in ((BAD,'linked_moved_member'),(NON_INT,'linked_index_type')):
            src.write_text(text)
            emit(base,tool,'main',reason)
        src.write_text(GOOD)
        emit(base,a.previous.resolve(),'main','unsupported_linked_read')
        _,code=emit(base,tool,'main')
        require(b'index_failed = true' in code, 'missing bounds check')
        binaries(base,a,GOOD,'value\nposition\nno position\nstart\nvalue\nposition\n替换\n'.encode())
    print('verified failed index cleanup, evaluation order, element lifetime, type and move rejection')
if __name__=='__main__':main()
