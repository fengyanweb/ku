"""Check explicit array snapshots followed by push and indexed writeback."""
import argparse
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.dont_write_bytecode = True

SOURCE = '''struct Shelf { names:[str], label:str }
struct Catalog { shelves:[Shelf] }
fn Extend(seed:Catalog,dst:int,src:int,entry:str):Catalog! {
    book=seed
    book.shelves[dst].names=book.shelves[src].names.clone().push(entry)
    return ok(book)
}
fn main():null! {
    rows:[Shelf]=[]
    rows=rows.push(Shelf{names:[],label:"left"})
    rows=rows.push(Shelf{names:["discard"+"ed"],label:"right"})
    catalog=Catalog{shelves:rows}
    catalog=Extend(catalog,0,0,"红"+"色")?
    catalog=Extend(catalog,0,0,"green"+"-2")?
    catalog=Extend(catalog,1,0,"blue"+"-3")?
    println(catalog.shelves[0].names.len())
    println(catalog.shelves[1].names.len())
    catalog.shelves[0].names=[]
    println(catalog.shelves[1].names[0])
    println(catalog.shelves[1].names[1])
    println(catalog.shelves[1].names[2])
    println(catalog.shelves[1].label)
    return ok(null)
}
'''
EXPECTED = '2\n3\n红色\ngreen-2\nblue-3\nright\n'.encode()
INTEGER = '''struct Sizes { values:[int] }
fn Replace(n:int):int! {
    rows:[Sizes]=[]
    rows=rows.push(Sizes{values:[2,4]})
    rows[0].values=rows[0].values.clone().push(n)
    return ok(rows[0].values[2])
}
fn main():null! {
    println(Replace(7)?)
    return ok(null)
}
'''
STABLE = '''struct Entry { label:str, names:[str] }
fn main():null! {
    names:[str]=[]
    name="qu"+"iet"
    names=names.push(name)
    row=Entry{label:"ready",names:names}
    println(row.names[0])
    return ok(null)
}
'''


def check_transfer(code):
    # Neither elide the first index nor touch the destination before a
    # successful push. The moved snapshot must be inert on scope exit.
    guards = [m.start() for m in re.finditer(rb'index_failed = true;', code)]
    assert len(guards) == 2, guards
    start = code.index(b'if (!ku_linked_str_array_clone_strings(', guards[0])
    push = re.search(rb'append_status = ku_linked_view_str_array_append_move\(&(t[0-9]+), ', code)
    assert push and start < push.start() < guards[1], 'receiver, push, destination order'
    failed = code.index(b'if (append_status != KU_STRUCT_ARRAY_OK) goto cleanup;', push.end())
    assert failed < guards[1], 'append failure must bypass writeback'
    drop = code.index(b'ku_managed_source_drop(', guards[1])
    take = code.index(b' = ' + push[1] + b';', drop)
    clear = code.index(push[1] + b' = (KuGuardStringArray){0};', take)
    cleanup = code.index(b'\ncleanup:', clear)
    assert b'ku_managed_source_drop(&' + push[1] + b');' in code[cleanup:]


def bounds(root, args, run, dst, src):
    root.mkdir()
    entry = root / 'main.ku'
    entry.write_text(SOURCE.replace('catalog,1,0,', f'catalog,{dst},{src},'), encoding='utf8')
    binary = root / 'bounded'
    driver = args.stage / 'bin/ku-stage5'
    if args.sanitize:
        out = root / 'units'
        run(root, driver, 'emit-c', entry, '-o', out)
        run(root, args.cc, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
            '-pedantic-errors', '-fsanitize=address,undefined', '-fno-sanitize-recover=all',
            '-I', out / 'include', *sorted(out.glob('provider-*/unit.c')), '-o', binary)
    else:
        run(root, driver, 'build', entry, '--cc', args.cc, '-o', binary)
    result = subprocess.run([binary], cwd=root, stdin=subprocess.DEVNULL, capture_output=True, timeout=8)
    assert result.returncode == 1 and not result.stdout, result
    index = src if src < 0 or src > 1 else dst
    assert result.stderr == f'array/index_out_of_bounds: index {index} out of bounds for length 2\n'.encode(), result


def main():
    if not __debug__:
        raise SystemExit('Assertions are required')
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('stage',type=Path)
    ap.add_argument('--ku',type=Path,required=True)
    ap.add_argument('--previous',type=Path,required=True)
    ap.add_argument('--cc',default='clang')
    ap.add_argument('--helpers',type=Path,default=Path(__file__).resolve().parent)
    ap.add_argument('--sanitize',action='store_true')
    ap.add_argument('--emit-only',action='store_true')
    args = ap.parse_args()
    for name in ('stage', 'ku', 'previous', 'helpers'):
        setattr(args, name, getattr(args,name).resolve(strict=True))
    sys.path.insert(0,str(args.helpers))
    from verify_int_iteration import emit
    from verify_record_reset import BAD as previous_clears
    from verify_finally_call import binaries, run
    compiler = args.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-clone-append-') as tmp:
        root = Path(tmp).resolve()
        (root/'modules.txt').write_text('main.ku\n')
        app = root/'main.ku'
        app.write_text(STABLE)
        assert emit(root,args.previous,'main') == emit(root,compiler,'main'), 'ordinary literal or push changed'
        # Run the old scalar array rejection verbatim. The earlier record
        # release contract remains frozen in verify_record_reset.
        reset, reason = previous_clears['string-array']
        app.write_text(reset)
        emit(root, args.previous, 'main', reason)
        emit(root, compiler, 'main')
        app.write_text(SOURCE)
        emit(root,args.previous,'Extend','undefined_linked_dependency')
        _, code = emit(root,compiler,'Extend')
        check_transfer(code)
        for fragment, replacement, reason in [
            ('.push(entry)', '.push(2)', 'linked_record_array_literal'),
            ('book.shelves[src].names.clone()', 'entry.clone()', 'linked_clone_append'),
            ('return ok(book)', 'println(entry) return ok(book)', 'unavailable_linked_binding'),
        ]:
            assert SOURCE.count(fragment) == 1
            app.write_text(SOURCE.replace(fragment,replacement))
            emit(root,compiler,'Extend',reason)
        app.write_text(INTEGER)
        emit(root,compiler,'Replace')
        print('original failure reproduced, indexed transfer order checked, three rejections, ordinary push unchanged',flush=True)
        if args.emit_only:
            return
        for label, source, expected in [('strings',SOURCE,EXPECTED),('integer',INTEGER,b'7\n'),('reset',reset,b'')]:
            folder=root/label
            folder.mkdir()
            binaries(folder,args,source,expected)
        bounds(root/'invalid-source',args,run,0,-1)
        bounds(root/'invalid-destination',args,run,2,0)
        print('same and different rows, preserved clone after old owner drop, integer append and both bounds failures')


if __name__ == '__main__':
    main()
