"""Differential checks for borrowed, checked arguments in boolean calls. No project-specific syntax."""
import argparse
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAMS = {
    'arguments': ("""fn Select(&items:[str], n:int):str! {
    println(n)
    if (n < 0) fail "invalid"
    return ok(items[n].clone())
}
fn Same(&left:str, &right:str):bool {
    return left == right
}
fn Compare(&items:[str], n:int, skip:bool):null! {
    if (!Same(Select(items,0)?,items[0])) fail "first"
    if (skip || !Same(Select(items,n)?,items[0])) println("different")
    if (!skip && Same(items[1],Select(items,n)?)) println("equal")
    if (skip) return ok(null)
    if (Same(Select(items,n)?,Select(items,-1)?)) fail "unreachable"
    return ok(null)
}
fn main():null! {
    rows=["alpha","beta"]
    Compare(rows,-1,true)?
    try { Compare(rows,1,false)? }
    catch (err) { println(err.message) }
    println(rows[0])
    return ok(null)
}
""", b'0\ndifferent\n0\n1\ndifferent\n1\nequal\n1\n-1\ninvalid\nalpha\n'),
    'mismatch': ("""fn Count(n:int):int! { return ok(n) }
fn Empty(&word:str):bool { return word == "" }
fn Bad(n:int):null! {
    if (!Empty(Count(n)?)) fail "bad"
    return ok(null)
}
fn main():null! { return Bad(1) }
""", None),
    'moved': ("""fn Take(word:str):str! { return ok(word) }
fn Same(&left:str, &right:str):bool { return left == right }
fn Bad(word:str):null! {
    if (!Same(word,Take(word)?)) fail "bad"
    println(word)
    return ok(null)
}
fn main():null! { return Bad("owned") }
""", None),
    'plain': ("""fn Select(&s:str):str! { return ok(s.clone()) }
fn Empty(&s:str):bool { return s == "" }
fn Bad(&word:str):bool {
    if (!Empty(Select(word)?)) return true
    return false
}
fn main():null! {
    println(Bad("a"))
    return ok(null)
}
""", None),
    'repeat': ("""fn Fetch(&text:str, n:int):str! {
    if (n < 0) fail "negative"
    return ok(text.clone())
}
fn Same(&left:str, &right:str):bool { return left == right }
fn Walk(&text:str):null! {
    for i in 4 {
        if (!Same(Fetch(text,i)?,text)) fail "mismatch"
        println(i)
    }
    return ok(null)
}
fn main():null! {
    Walk("present")?
    return ok(null)
}
""", b'0\n1\n2\n3\n'),
}

def main():
    if not __debug__:
        raise SystemExit("assertions required")
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage',type=Path)
    parser.add_argument('--previous',type=Path,required=True)
    parser.add_argument('--ku',type=Path,required=True)
    parser.add_argument('--cc',default='clang')
    parser.add_argument('--sanitize',action='store_true')
    args=parser.parse_args()
    for key in ('stage','previous','ku'):
        setattr(args,key,getattr(args,key).resolve(strict=True))
    compiler=args.stage/'bin/ku-bootstrap'
    for label,(program,expected) in PROGRAMS.items():
        with TemporaryDirectory(prefix='bool-arg-') as temp:
            root=Path(temp)
            (root/'modules.txt').write_text('main.ku\n')
            source=root/'main.ku'
            source.write_text(program)
            if expected is not None:
                provider={'repeat':'Walk','arguments':'Compare'}[label]
                emit(root,args.previous,provider,'unsupported_linked_read')
                emit(root,compiler,provider)
                binaries(root,args,program,expected)
            else:
                for cmd in ([compiler,'emit-unit','modules.txt','Bad'], [args.ku,'check',source]):
                    result=subprocess.run(cmd,cwd=root,capture_output=True,timeout=12)
                    assert result.returncode==1 and result.stderr, (cmd,result)
            print(label,'OK')

if __name__=="__main__":
    main()
