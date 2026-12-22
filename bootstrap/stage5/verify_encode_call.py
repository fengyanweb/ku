#!/usr/bin/env python3
"""Pick the linked JSON encoder from a call's signature, evaluating it once."""
import argparse
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from verify_finally_call import binaries
from verify_int_iteration import emit

PROGRAM = r'''fn List(&suffix:str):[str] {
    println("produced")
    result:[str] = []
    result = result.push(suffix.clone())
    result = result.push("b")
    return result
}
fn Encode(&text:str):str! { return json.encode(List(text)) }
fn main():null! {
    text = "中" + "a"
    println(Encode(text)?)
    encoded = json.stringify(List(text))?
    println(encoded)
    values = List(text)
    line = json.encode(values)?
    println(line)
    println(values.len())
    return ok(null)
}
'''
CONTROL = '''fn Echo(&s:str):str { return s.clone() }
fn Render(&s:str):str! { return json.encode(Echo(s)) }
'''
INVALID = '''fn Value():int { return 5 }
fn Render():str! { return json.encode(Value()) }
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    args = parser.parse_args()
    for key in ('stage', 'previous', 'ku'):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    tool = args.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-encode-call-') as folder:
        root = Path(folder)
        src = root / 'main.ku'
        (root / 'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(CONTROL)
        if emit(root, args.previous, 'Render') != emit(root, tool, 'Render'):
            raise AssertionError('changed string call output')
        src.write_text(INVALID)
        emit(root, tool, 'Render', 'linked_argument_type')
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Encode', 'linked_argument_type')
        plan, _ = emit(root, tool, 'Encode')
        ids = [d['node'] for d in json.loads(plan)['dependencies'] if d['source_path'] == 'std/json.ku']
        if ids != [18]:
            raise AssertionError(ids)
        binaries(root, args, PROGRAM, ('produced\n["中a","b"]\n' * 3 + '2\n').encode())
        print('verified call result, array loan, exact-once side effects and string plan')


if __name__ == '__main__':
    main()
