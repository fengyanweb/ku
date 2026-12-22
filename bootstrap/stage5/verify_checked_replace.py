"""Exercise checked replacement calls and verify unchanged ordinary emission."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse
import json
import re

from verify_chain_replace import SINGLE, BORROWED, PROGRAM as CHAIN
from verify_finally_call import binaries
from verify_int_iteration import emit


PROGRAM = '''struct Element { key:str }
fn Build(&items:[Element], &key:str, suffix:str, &mode:str):str! {
    println(mode)
    if (mode == "bad") fail "builder failed"
    if (items.len() != 1) fail "count"
    return ok(key.clone() + suffix)
}
fn Render(&items:[Element], &item:Element, &mode:str):str! {
    line = "A" + "@A"
    line = line.replace("@", Build(items, item.key, "!", mode)?)
    return ok(line)
}
fn Marker(&text:str):str {
    println(text)
    return text.clone()
}
fn Chained(&items:[Element], &item:Element, &mode:str):str! {
    line = "A" + "%A"
    line = line.replace("%","@").replace(Marker("@"),Build(items, item.key, "!", mode)?).replace("A","X")
    return ok(line)
}
fn main():null! {
    item = Element { key:"字" }
    items = [Element { key:"list" }]
    println(Render(items,item,"left")?)
    try { println(Chained(items,item,"bad")?) }
    catch (e) { println(e.message) }
    for i in 2 {
        println(Chained(items,item,"right")?)
    }
    println(item.key)
    return ok(null)
}
'''
OUTPUT = 'left\nA字!A\n@\nbad\nbuilder failed\n@\nright\nX字!X\n@\nright\nX字!X\n字\n'.encode()

TRANSFER = '''fn Consume(value:str):str! { return ok(value + "!") }
fn Transfer():null! {
    line = "a" + "b"
    first = line.replace("a", Consume(line)?)
    println(first)
    token = "k" + "ey"
    text = "key" + "s"
    second = text.replace(token, Consume(token)?)
    println(second)
    other = "+" + "+"
    third = text.replace("s", Consume(other)?)
    println(third)
    whole = "h" + "i"
    pattern = "x" + ""
    fourth = whole.replace(pattern.replace("x", Consume(whole)?), "-")
    println(fourth)
    return ok(null)
}
fn main():null! { Transfer()? return ok(null) }
'''
TRANSFER_EXPECTED=b'ab!b\nkey!s\nkey++!\nhi\n'
JSON = '''fn Format():str! {
    value = json.decode("123")?
    line = "@" + "@"
    return ok(line.replace("@",json.encode(value)?))
}
'''
BAD = [
    (BORROWED, 'Change', 'linked_replace_borrow'),
    (CHAIN.replace('"b","B"', '"b",2'), 'Change', 'linked_replace_type'),
    (CHAIN.replace('"b","B"', '"b"'), 'Change', 'linked_replace_shape'),
    (CHAIN.replace('.replace("b","B")', '.replace("b","B")'*36), 'Change', 'linked_expression_depth'),
    ('''fn Count():int! { return ok(2) }
fn Test(line:str):str! { return ok(line.replace("x",Count()?)) }
''','Test','linked_replace_type'),
    ('''fn Value():str! { return ok("v") }
fn Test(line:str):str { return line.replace("x",Value()?) }
''','Test','linked_value_failure'),
    ('''fn Value(s:str):str! { return ok(s) }
fn Test(line:str):str! { return ok(line.replace("x",Value(2)?)) }
''','Test','call_argument_type'),
    ('''fn Value(s:str):str! { return ok(s) }
fn Test(&line:str):str! { return ok(line.replace("x",Value("ok")?)) }
''','Test','linked_replace_borrow'),
    (TRANSFER.replace('println(fourth)', 'println(whole)'), 'Transfer', 'read_after_owned_transfer'),
    (TRANSFER.replace('println(first)', 'println(line)'), 'Transfer', 'read_after_owned_transfer'),
    (TRANSFER.replace('println(second)', 'println(token)'), 'Transfer', 'read_after_owned_transfer'),
    (TRANSFER.replace('println(third)', 'println(other)'), 'Transfer', 'read_after_owned_transfer'),
]


def verify(compiler, args, root):
    (root/'modules.txt').write_text('main.ku\n')
    entry=root/'main.ku'
    for fn, source in [('Change',SINGLE),('Change',CHAIN),('Format',JSON)]:
        entry.write_text(source)
        if emit(root, args.previous, fn)!=emit(root, compiler, fn):
            raise AssertionError(('changed prior plan or C',fn))
    for source, name, count in [(PROGRAM,'Render',1),(PROGRAM,'Chained',3),(TRANSFER,'Transfer',5)]:
        entry.write_text(source)
        emit(root, args.previous, name,'unsupported_linked_read')
        plan,code=emit(root,compiler,name)
        if json.loads(plan)['mode']!='linked-null' or code.count(b'= ku_scalar_string_replace(')!=count:
            raise AssertionError(('wrong replacement count or mode',name))
        # Three operands in Transfer lose ownership before
        # replacement. Every other prefix must remain zero-copy.
        retained=len(re.findall(rb'if \(!ku_linked_clone_string\([^;\n]*&lhs[0-9]+\)', code))
        if retained!=(3 if name=='Transfer' else 0):
            raise AssertionError(('unexpected prefix snapshots',name,retained))
    for source,name,diagnostic in BAD:
        entry.write_text(source)
        emit(root,compiler,name,diagnostic)
        # The name checker rejects these before linked lowering. Compare the
        # full diagnostics including source offsets with the previous compiler.
        if diagnostic in ('read_after_owned_transfer','call_argument_type','linked_replace_borrow') or name=='Change':
            import subprocess
            for mode in ('emit-unit-plan','emit-unit'):
                def reject(tool):
                    result=subprocess.run([tool, mode, 'modules.txt',name],cwd=root,capture_output=True,timeout=15)
                    if result.returncode!=1 or result.stdout or diagnostic.encode() not in result.stderr:
                        raise AssertionError((mode,name,result.returncode,result.stderr))
                    return result.stderr
                assert reject(compiler)==reject(args.previous), (name,diagnostic)
    print('Original plan/C identity, checked calls, snapshots and negative diagnostics verified',flush=True)
    for i,(source,expected) in enumerate(((PROGRAM,OUTPUT),(TRANSFER,TRANSFER_EXPECTED))):
        folder=root/('binary-'+str(i))
        folder.mkdir()
        binaries(folder,args,source,expected)
    print('Checked replacements match independent native output and recovery. Sanitizers:',args.sanitize,flush=True)


def main():
    if not __debug__: raise SystemExit('assertions required')
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage',type=Path)
    parser.add_argument('--previous',type=Path,required=True)
    parser.add_argument('--ku',type=Path,required=True)
    parser.add_argument('--cc',default='clang')
    parser.add_argument('--sanitize',action='store_true')
    args=parser.parse_args()
    for key in ('stage','previous','ku'):
        setattr(args,key,getattr(args,key).resolve(strict=True))
    with TemporaryDirectory(prefix='checked-replace-') as folder:
        verify(args.stage/'bin/ku-bootstrap',args,Path(folder))


if __name__=='__main__':
    main()
