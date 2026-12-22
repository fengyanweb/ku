"""Checked dynamic JSON through ordinary linked providers and the original C ABI."""
import argparse
from pathlib import Path
import subprocess
import tempfile

from verify_linked_dict import compile_units


MAIN = '''import {cli} from "std"
import {Read} from "./read.ku"
fn main():null! {
    args = cli.args()?
    text = args[0].clone()
    result = Read(text)?
    println(result)
    return ok(null)
}
'''
LIB = '''fn Copy(&text:str):str! {
    return ok(text.clone())
}

fn Read(&text:str):str! {
    response = json.decode(Copy(text)?)?
    reason = response["error"]?.as_str()?
    if (reason != "") { fail reason }
    count = response["status"]?.as_int()?
    if (count == 0) { return ok("early") }
    key = "value"
    return response[key]?.as_str()
}
'''
# This case has both a previously bound owned value and an unbound checked
# temporary when the final conversion fails. The catch must survive the unwind.
CATCH = '''import "std.json"
fn Read(&text:str):str! {
    try {
        first = json.parse(text)?
        value = first["value"]?.as_str()?
        next = json.parse(value)?
        return next["value"]?.as_str()
    } catch (e) { return ok(e.code.clone()) }
}
'''
CASES = [
    (r'{"error":"","value":"\u4e2d\u0000\u6587","status":3}', 0, "中\0文\n".encode(), b""),
    (r'{"error":"","value":"\ud83d\udc4b","status":-1}', 0, "👋\n".encode(), b""),
    (r'{"error":"","status":0}', 0, b'early\n', b''),
    (r'{"error":"error branch"}', 1, b'', b'error branch\n'),
    (r'{"error":"", "status":1}', 1, b'', b'missing object key: value\n'),
    (r'{"error":"","status":9,"value":["nested",{"data":9}]}', 1, b'', b'expected str value\n'),
    (r'{"error":"","status":"9"}', 1, b'', b'expected int value\n'),
    (r'{"error":null}', 1, b'', b'expected str value\n'),
    (r'{"error":"","value":"x", "status":2}trailing', 1, b'', None),
    (r'{"error":"","value":"\uD800"}', 1, b'', None),
]
CAUGHT = [
    (r'{"value":"{\"value\":\"ok\"}"}', 0, b'ok\n', b''),
    (r'{"value":"invalid"}', 0, b'parse_error\n', b''),
    (r'{"wrong":true}', 0, b'missing_key\n', b''),
]
BAD = {
    'move': 'd=json.parse(text)? v=d return d["x"]?.as_str()',
    'shadow': 'json=1 d=json.decode(text)? return d["v"]?.as_str()',
    'input': 'd=json.decode(3)? return d["v"]?.as_str()',
    'tail': 'd=json.decode(text)? return d["x"]?.as_int()',
    'argument': 'd=json.decode(text)? return d["x"]?.as_str(1)',
}


def run(cwd, *argv, reject=False):
    step = subprocess.run(argv, cwd=cwd, stdin=subprocess.DEVNULL, capture_output=True, timeout=90)
    rejected = step.returncode in (1, 2) and bool(step.stderr)
    if (reject and not rejected) or (not reject and step.returncode != 0):
        raise AssertionError((argv, step.returncode, step.stderr[:500]))


def execute(root, program, text):
    p = subprocess.run([program, text], cwd=root, stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
    if b'Sanitizer' in p.stderr or b'runtime error:' in p.stderr:
        raise AssertionError((program, p.stderr[:500]))
    return p.returncode, p.stdout, p.stderr


def verify(root, args, lib, cases):
    source = root / 'source'
    source.mkdir()
    (source / 'main.ku').write_text(MAIN, encoding='utf-8')
    (source / 'read.ku').write_text(lib, encoding='utf-8')
    driver = args.stage / 'bin/ku-stage5'
    native, program, emit = root / 'reference', root / 'program', root / 'emit'
    run(source, args.ku, 'build', 'main.ku', '--offline', '--release', '-o', native)
    run(source, driver, 'check', 'main.ku')
    run(source, driver, 'emit-c', 'main.ku', '-o', emit)
    run(source, driver, 'build', 'main.ku', '--cc', args.cc, '-o', program)
    if (emit / 'include/linked_json.h').read_bytes() != (args.stage / 'bootstrap/stage5/runtime/linked_json.h').read_bytes():
        raise AssertionError('unmatched reader')
    bodies = [f.read_bytes() for f in emit.glob('provider-*/emitted.c')]
    providers = [b for b in bodies if b'#include "linked_json.h"' in b]
    if len(providers) != 1 or not all(x in providers[0] for x in
                                    (b'ku_lj_json_parse(', b'ku_lj_project_str(', b'ku_lj_value_drop(&')):
        raise AssertionError('missing the linked JSON provider')
    instrumented = root / 'asan'
    compile_units(root, args.cc, emit, instrumented)
    source.rename(root / 'removed')
    for text, code, out, err in cases:
        actual = execute(root, native, text)
        if actual[:2] != (code, out) or (err is not None and actual[2] != err) or (code and not actual[2]):
            raise AssertionError(('reference', text, actual))
        for executable in (program, instrumented):
            result = execute(root, executable, text)
            if result != actual:
                raise AssertionError((executable, text, result, actual))
    print('passed', len(cases), 'dynamic inputs', flush=True)


def check_invalid(root, args):
    driver = args.stage / 'bin/ku-stage5'
    app = root / 'main.ku'
    app.write_text(MAIN, encoding='utf-8')
    for name, body in BAD.items():
        (root / 'read.ku').write_text('fn Read(&text:str):str! { ' + body + ' }\n', encoding='utf-8')
        run(root, args.ku, 'check', app, reject=True)
        run(root, driver, 'check', app, reject=True)
        run(root, driver, 'build', app, '-o', root / name, reject=True)
        if (root / name).exists():
            raise AssertionError((name, 'invalid output'))
        print('rejected', name, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    args.stage = args.stage.resolve()
    args.ku = args.ku.resolve()
    for lib, cases in [(LIB, CASES), (CATCH, CAUGHT)]:
        with tempfile.TemporaryDirectory() as tmp:
            verify(Path(tmp).resolve(), args, lib, cases)
    with tempfile.TemporaryDirectory() as tmp:
        check_invalid(Path(tmp).resolve(), args)
