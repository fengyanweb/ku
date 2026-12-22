#!/usr/bin/env python3
"""Check ownership of array literals and direct checked [str] iteration; optionally test installed binaries."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

LITERAL = '''fn main(): null! {
    value = "尾"
    for item in ["雪", "skip", "", value, "stop", "unused"] {
        if (item == "skip") continue
        if (item == "stop") break
        println(item)
    }
    return ok(null)
}
'''
DIRECT = '''import { fs } from "std"
fn main(): null! {
    origin = "a"
    for path in fs.read_dir(origin.clone())? {
        if (!path.ends_with(".ku")) continue
        println(origin)
    }
    return ok(null)
}
'''
NESTED = '''import { fs } from "std"
fn main(): null! {
    for dir in ["a", "b"] {
        for path in fs.read_dir(dir.clone())? {
            if (!path.ends_with(".ku")) continue
            println(dir)
        }
    }
    return ok(null)
}
'''
CHARS = '''fn main(): null! {
    text = "A雪"
    for ch in text.chars() { println(ch) }
    return ok(null)
}
'''
SINGLE = '''fn main(): null! {
    for item in ["only"] { println(item) }
    return ok(null)
}
'''
WALK = '''fn Walk(&view: str): null! {
    for item in ["start", view] { println(item) }
    return ok(null)
}
'''
OK = {
    'literal': (LITERAL, '雪\n\n尾\n'.encode()),
    'single': (SINGLE, b'only\n'),
    'direct': (DIRECT, b'a\na\n'),
    'nested': (NESTED, b'a\na\nb\n'),
    'chars': (CHARS, 'A\n雪\n'.encode()),
}
NO = {
    'mixed': (SINGLE.replace('["only"]','["only",1]'), b'linked_record_array_literal'),
    'scope': (SINGLE.replace('    for item','    item = ""\n    for item'), b'linked_record_for_scope'),
    'borrow': (WALK, b'linked_record_array_literal'),
    'moved': (LITERAL.replace('    return ok(null)', '    println(value)\n    return ok(null)'), b'unavailable_linked_binding'),
    'arity': (DIRECT.replace('fs.read_dir(origin.clone())','fs.read_dir()'), b'linked_dependency_arity'),
}


def run(folder, *cmd, bad=False):
    proc = subprocess.run(cmd, cwd=folder, stdin=subprocess.DEVNULL, capture_output=True, timeout=90)
    if proc.returncode != int(bad) or bool(proc.stderr) != bad:
        raise ValueError((folder.name, cmd, proc.returncode, proc.stdout[:180], proc.stderr[:450]))
    return proc.stdout, proc.stderr


def emit(root, core, target='main', error=None):
    outputs = []
    for op in ('emit-unit-plan', 'emit-unit'):
        out, err = run(root, core, op, 'modules.txt', target, bad=bool(error))
        if error and (out or error not in err):
            raise ValueError((root.name, op, error, out[:120], err[:300]))
        outputs.append(out)
    return tuple(outputs)


def runtime(root, key, args, want):
    app = root / 'main.ku'
    emitted = root / 'emitted'
    run(root, args.ku, 'build', '--offline', '--release', app, '-o', root / 'oracle')
    run(root, args.stage / 'bin/ku-stage5', 'emit-c', app, '-o', emitted)
    providers = [p['unit']['builtin'] for p in json.loads((emitted / 'link-plan.json').read_bytes())['providers']
                 if 'builtin' in p['unit']]
    expected = [['std/fs.ku', 14]] if key in ('direct','nested') else []
    if providers != expected:
        raise ValueError((key, 'unexpected builtin providers', providers))
    run(root, args.cc, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-pedantic-errors',
        '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', emitted / 'include',
        *sorted(emitted.glob('provider-*/unit.c')), '-o', root / 'checked')
    if key in ('direct','nested'):
        (root / 'a').mkdir()
        (root / 'b').mkdir()
        for path in ('a/1.ku', 'a/字.ku', 'a/drop.txt', 'b/2.ku'):
            (root / path).touch()
    for exe in ('oracle','checked'):
        out,_ = run(root, root / exe)
        if out != want:
            raise ValueError((key,exe,want,out[:140]))
    if key == 'nested':
        (root / 'b').rename(root / 'missing')
        # The second checked call fails after the first directory has been
        # consumed. No second iteration or use of the failed result is allowed.
        for exe in ('oracle','checked'):
            out,err = run(root, root / exe, bad=True)
            if out != b'a\na\n' or err != b'failed to read directory\n':
                raise ValueError((key,exe,out[:140],err[:190]))


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('core', type=Path)
    ap.add_argument('--previous', type=Path, required=True)
    ap.add_argument('--stage', type=Path)
    ap.add_argument('--ku', type=Path)
    ap.add_argument('--cc', default='clang')
    args = ap.parse_args()
    if bool(args.stage) != bool(args.ku):
        ap.error('pass --stage and --ku together')
    args.core = args.core.resolve(strict=True)
    args.previous = args.previous.resolve(strict=True)
    if args.stage:
        args.stage = args.stage.resolve(strict=True)
        args.ku = args.ku.resolve(strict=True)
        if (args.stage / 'bin/ku-bootstrap').read_bytes() != args.core.read_bytes():
            ap.error('core and installed compiler differ')
    with tempfile.TemporaryDirectory(prefix='literal-iteration-') as work:
        for key, (source, want) in {**OK, **NO}.items():
            root = Path(work).resolve() / key
            root.mkdir()
            (root / 'modules.txt').write_bytes(b'main.ku\n')
            (root / 'main.ku').write_text(source, encoding='utf8')
            if key in NO:
                emit(root,args.core,'Walk' if key == 'borrow' else 'main',want)
            else:
                plan, code = emit(root,args.core)
                if key in ('chars','direct'):
                    if (plan,code) != emit(root,args.previous):
                        raise ValueError((key,'ordinary iteration provider changed'))
                else:
                    emit(root,args.previous,error=b'unsupported_linked_for')
                    if json.loads(plan)['mode'] != 'linked-null' or any(part not in code for part in (
                            b'ku_linked_view_str_array_append_move(', b'_strings', b' = (KuProjectionString){0};')):
                        raise ValueError((key,'missing owned literal transfer'))
                    if b'if (!ku_linked_str_array_clone_strings(' in code:
                        raise ValueError((key,'redundant snapshot of a fresh literal'))
                if args.stage:
                    runtime(root,key,args,want)
            print(key, 'ok', flush=True)


if __name__ == '__main__':
    main()
