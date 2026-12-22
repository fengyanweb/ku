#!/usr/bin/env python3
"""Differential checks for checked map rebinds, JSON bool and explicit temporary roots."""
import argparse
import json
from pathlib import Path
import re
import shutil
import sys
from tempfile import TemporaryDirectory

sys.dont_write_bytecode = True
STABLE = '''fn Existing(flag:bool):null! {
    table={}
    table["key"]=14
    before=table.get_or("key",1).as_int()?
    count=5
    if (flag) count=before+1
    println(count)
    return ok(null)
}
fn Label(item:KuValue):str! {
    return ok(item[0]?.as_str()?)
}
fn Clone(value:KuValue):null! {
    println(Label(value.clone())?)
    return ok(null)
}
'''
PROGRAM = r'''fn Flag(row:KuValue):null! {
    mode=row["flag"]?
    if (mode!=true && mode!=false) {
        println("invalid")
        return ok(null)
    }
    checked=mode==true
    if (checked && true==mode) println("yes")
    if (false==mode) println("no")
    return ok(null)
}
fn First(&files:KuValue):str! {
    first=files.clone()[0]?.as_str()?
    return ok(first)
}
fn Number(row:KuValue):int! {
    return row.clone()["value"]?.as_int()
}
fn Read(raw:str):null! {
    files=json.decode(raw)?
    try { println(First(files)?) }
    catch (err) { println(err.code) }
    println(json.encode(files)?)
    return ok(null)
}
fn Table(active:bool):null! {
    names={}
    names["found"]=42
    subject=9
    if (active) {
        key="fo"+"und"
        subject=names.get_or(key,0).as_int()?
    }
    println(subject)
    subject=names.get_or("unknown",subject).as_int()?
    println(subject)
    return ok(null)
}
fn main():null! {
    Flag(json.decode("{\"flag\":true}")?)?
    Flag(json.decode("{\"flag\":false}")?)?
    Flag(json.decode("{\"flag\":1}")?)?
    Flag(json.decode("{\"flag\":null}")?)?
    Flag(json.decode("{\"flag\":\"true\"}")?)?
    Read("[\"a.cpp\"]")?
    Read("[]")?
    Read("[false]")?
    Read("[\"b.cpp\"]")?
    println(Number(json.decode("{\"value\":37}")?)?)
    Table(false)?
    Table(true)?
    return ok(null)
}
'''
EXPECTED = (b'yes\nno\ninvalid\ninvalid\ninvalid\na.cpp\n["a.cpp"]\nindex_out_of_bounds\n[]\n'
            b'type_mismatch\n[false]\nb.cpp\n["b.cpp"]\n37\n9\n9\n42\n42\n')
BAD = [
    ('bare-view', 'fn Bad(&row:KuValue):str! { return ok(row[0]?.as_str()?) }', 'linked_borrowed_lookup'),
    ('moved', '''fn Use(row:KuValue):str! { return json.encode(row) }
fn Bad(row:KuValue):str! {
    println(Use(row)?)
    return ok(row.clone()[0]?.as_str()?)
}''', 'unavailable_linked_binding'),
    ('type', '''fn Bad():null! {
    map={}
    map["x"]=42
    flag=true
    flag=map.get_or("x",1).as_int()?
    return ok(null)
}''', 'linked_copy_assignment'),
    ('fallback', '''fn Bad():null! {
    map={}
    map["x"]=42
    x=0
    x=map.get_or("x","wrong").as_int()?
    return ok(null)
}''', 'linked_dictionary_type'),
    ('plain', '''fn Bad():int {
    map={}
    map["x"]=42
    x=0
    x=map.get_or("x",0).as_int()?
    return x
}''', 'linked_value_failure'),
    ('compare', 'fn Bad(row:KuValue):null! { if (row<true) println("never") return ok(null) }',
     'linked_binary_type'),
]
DRIVER = (
    ('src/plan.ku', 'declaration', 'linked_binary_type', b'.tag == KU_LJ_BOOL'),
    ('src/numeric_lower.ku', 'NumericLower', 'undefined_linked_dependency', b'(void)ku_ob_get('),
    ('src/interop.ku', 'cppFiles', 'undefined_linked_dependency', b'ku_lj_project_index_str(json_root'),
)


def require(value, reason):
    if not value:
        raise AssertionError(reason)


def check_clone(code, projection, view):
    [temp] = re.findall(rb'KuLJValue (json_root[0-9]+) = \{0\};', code)
    clone = b'if (!ku_lj_value_try_clone('
    call = b'ku_lj_project_' + projection + b'(' + temp + b','
    drop = b'ku_lj_value_drop(&' + temp + b');'
    for fragment in (clone, call, drop):
        require(code.count(fragment) == 1, ('missing or duplicate', fragment))
    positions = [code.index(x) for x in (clone, call, drop)]
    require(positions == sorted(positions), 'clone/use/drop order')
    require(b'out_of_memory = true; goto cleanup;' in code[positions[0]:positions[1]], 'OOM')
    require(b'goto ' not in code[positions[1]:positions[2]], 'handoff skipped')
    if view:
        require(b'ku_lj_value_drop(&a0)' not in code and b'ku_lj_value_drop(&(*a0))' not in code, 'view was consumed')


def driver_probe(root, args, tool):
    from verify_bool_fields import STRICT, sha
    from verify_int_iteration import emit
    from verify_finally_call import run
    problems = []
    work = root/'driver'
    work.mkdir()
    shutil.copytree(args.driver/'src', work/'src')
    for name in ('ku.lock', 'ku.mod'):
        shutil.copyfile(args.driver/name, work/name)
    for entry, fn, diagnostic, pattern in DRIVER:
        try:
            graph = run(work, args.stage/'bin/ku-graph', entry)
            (work/'modules.txt').write_bytes(graph)
            emit(work, args.previous, fn, diagnostic)
            plan, code = emit(work, tool, fn)
            require(json.loads(plan)['export']['source_name'] == fn, fn)
            require(pattern in code, (entry, 'lowering missing', pattern))
            (work/'unit.c').write_bytes(code)
            run(work, args.cc, *STRICT, '-I', args.stage/'bootstrap/stage5/runtime','-I',args.stage/'bootstrap/stage5/core/bootstrap/tools/compiler_driver',
                '-c', 'unit.c', '-o', fn + '.o')
            print(entry, fn, 'compiled provider', sha(work/entry), sha(work/(fn+'.o')), flush=True)
        except AssertionError as exc:
            problems.append((entry, fn, str(exc)))
            print('provider failed', problems[-1], flush=True)
    for source in (args.driver/'src').rglob('*.ku'):
        require(sha(source) == sha(work/source.relative_to(args.driver)), source)
    require(not problems, problems)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('stage', type=Path)
    p.add_argument('--previous', type=Path, required=True)
    p.add_argument('--ku', type=Path, required=True)
    p.add_argument('--tests', type=Path, default=Path(__file__).resolve().parent)
    p.add_argument('--cc', default='clang')
    p.add_argument('--driver', type=Path)
    p.add_argument('--sanitize', action='store_true')
    args = p.parse_args()
    if not __debug__:
        p.error('shared helpers require assertions')
    for key in ('stage','previous','ku','tests','driver'):
        if getattr(args,key):
            setattr(args,key,getattr(args,key).resolve(strict=True))
    sys.path.insert(0, str(args.tests))
    from verify_finally_call import binaries
    from verify_int_iteration import emit
    tool = args.stage/'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-jsonaccess-') as folder:
        root = Path(folder).resolve()
        source = root/'main.ku'
        (root/'modules.txt').write_bytes(b'main.ku\n')
        source.write_text(STABLE, encoding='utf-8')
        for name in ('Existing', 'Label', 'Clone'):
            require(emit(root, tool, name) == emit(root, args.previous, name), name + ' changed')
        source.write_text(PROGRAM, encoding='utf-8')
        for name in ('Flag', 'Table', 'First'):
            emit(root, args.previous, name,
                 'linked_binary_type' if name=='Flag' else 'undefined_linked_dependency')
        _, flag = emit(root, tool, 'Flag')
        require(flag.count(b'.tag == KU_LJ_BOOL &&') == 5, 'missing safe tag tests')
        _, table = emit(root, tool, 'Table')
        require(table.count(b'(void)ku_ob_get(') == 2, 'lookup missing or repeated')
        check_clone(emit(root, tool, 'First')[1], b'index_str', True)
        check_clone(emit(root, tool, 'Number')[1], b'int', False)
        for label, text, code in BAD:
            source.write_text(text+'\n', encoding='utf-8')
            emit(root, tool, 'Bad', code)
            print('rejected',label,code,flush=True)
        binaries(root, args, PROGRAM, EXPECTED)
        print('stable providers, explicit clones, failed projections, checked rebind and JSON bool', flush=True)
        if args.driver:
            driver_probe(root, args, tool)


if __name__ == '__main__':
    main()
