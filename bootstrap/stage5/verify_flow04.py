#!/usr/bin/env python3
"""Check declared IR structure, diagnostics, and linked compatibility.

Invoke from a source checkout with paths to the new and baseline ku-flow.
No code generation, projection onto a simpler sample or source rewrite.
"""
from argparse import ArgumentParser
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import tempfile

from verify_compat import ROOT, corpus


def invoke(executable, root, mode, source):
    (root / 'mode').write_text(mode, encoding='utf-8')
    (root / 'module.ku').write_bytes(source)
    proc = subprocess.run([executable], cwd=root, capture_output=True, timeout=20)
    if proc.returncode not in (0, 1) or (proc.returncode and proc.stdout):
        raise ValueError(f'partial IR or invalid exit {proc.returncode}: {proc.stderr[:300]}')
    return proc.returncode, proc.stdout, proc.stderr


def check_tree(source, data):
    nodes = [json.loads(line) for line in data.splitlines()]
    forest = []
    for index, n in enumerate(nodes, 1):
        start, end = n['span']
        if n['id'] != index or not 0 <= start <= end <= len(source):
            raise ValueError(f'invalid id or byte interval {n!r}')
        source[start:end].decode('utf-8')
        if n['kind'] in ('Variable', 'Function', 'FunctionExpr') and '#' in n['text']:
            raise ValueError(f'leaked temporary symbol {n!r}')
        children = n['args'] + [child for region in n['regions'] for child in region]
        if children:
            if children != forest[-len(children):]:
                raise ValueError(f'not a contiguous post-order tree at {n!r}')
            del forest[-len(children):]
        forest.append(index)
    if forest != [len(nodes)] or nodes[-1]['kind'] != 'Program':
        raise ValueError('missing program root')
    return nodes


def check_cases(root, current, previous):
    newly_accepted = []
    same = 0
    cases = list(corpus())
    if len(cases) != 156:
        raise ValueError('fixture count mismatch')
    for label, original, _ in cases:
        if invoke(current, root, 'linked', original) != invoke(previous, root, 'linked', original):
            raise ValueError(f'{label}: frozen linked result changed')
        old = invoke(previous, root, 'declared', original)
        new = invoke(current, root, 'declared', original)
        if new[0] or new[2]:
            raise ValueError(f'{label}: declared reader failed {new[2]!r}')
        check_tree(original, new[1])
        if old[0]:
            newly_accepted.append(label)
        elif old != new:
            raise ValueError(f'{label}: declared IR changed')
        else:
            same += 1
    return {'linked_identical': len(cases), 'declared_identical': same,
            'declared_accepted': len(cases), 'declared_new': newly_accepted}


def check_additional(root, current):
    def read(source):
        code, text, error = invoke(current, root, 'declared', source)
        if code or error:
            raise ValueError(f'declared IR: {error!r}')
        return check_tree(source, text)

    source = (ROOT / 'tests/fixtures/dev03/escaping_boundary.ku').read_bytes()
    tree = read(source)
    closure, = [n for n in tree if n['kind'] == 'FunctionExpr']
    returned = tree[closure['regions'][0][0]-1]
    if (source[slice(*closure['span'])] != b'(step:int) => base + step'
            or returned['kind'] != 'Return' or source[slice(*returned['span'])] != b'base + step'
            or [tree[i-1]['kind'] for i in closure['args']] != ['Parameter']):
        raise ValueError('arrow parameter, implicit return or byte ranges differ')
    source = (ROOT / 'examples/closure.ku').read_bytes()
    blocks = [n for n in read(source) if n['kind'] == 'FunctionExpr']
    if [(len(n['args']), len(n['regions'][0])) for n in blocks] != [(1, 1), (0, 2)]:
        raise ValueError('block-bodied closures lost parameters or statements')
    source = ('fn main(){println("中文") a=[fn():fn():int{return fn():int{return 8}},'
              'fn():fn():int{return fn():int{return 2}}]}').encode()
    bodies = [source[slice(*n['span'])] for n in read(source) if n['kind'] == 'FunctionExpr']
    if bodies != [b'fn():int{return 8}', b'fn():fn():int{return fn():int{return 8}}',
                  b'fn():int{return 2}', b'fn():fn():int{return fn():int{return 2}}']:
        raise ValueError('nested callbacks out of order or incorrect UTF-8 offsets')
    source = (ROOT / 'examples/control_flow.ku').read_bytes()
    ops = read(source)
    step, = [n for n in ops if n['kind'] == 'CompoundAssign' and source[slice(*n['span'])] == b'i++']
    one = ops[step['args'][1]-1]
    if step['text'] != '+' or one['value'] != 1 or one['kind'] != 'Int' or one['span'] != step['span']:
        raise ValueError('postfix update lost its operation, operand, or byte range')
    source = b'fn main(){i=3 if(true) i-- else if(false) i++ else { i=4 } println(i)}'
    nodes = read(source)
    branches = [n for n in nodes if n['kind'] == 'If']
    if (len(branches) != 2 or branches[-1]['regions'][1] != [branches[0]['id']]
            or [n['text'] for n in nodes if n['kind'] == 'CompoundAssign'] != ['-', '+']):
        raise ValueError('else association or update direction changed')
    source = b'fn main():null!{if(true){return ok(null)} else fail "error"}'
    nodes = read(source)
    branch, = [n for n in nodes if n['kind'] == 'If']
    if nodes[branch['regions'][1][0]-1]['kind'] != 'Fail':
        raise ValueError('lost fail branch')
    def array(n):
        return b'fn main(){a=[' + b','.join([b'fn(){}'] * n) + b']}'
    if sum(n['kind'] == 'FunctionExpr' for n in read(array(32))) != 32:
        raise ValueError('incorrect closure count at limit')
    bad = [array(33), b'fn main(){i=0 println(i++)}', b'fn main(){i=0 x=i++}',
           b'fn main(){i=0 i++++}', b'fn main(){i=0 i++ + 3}',
           b'fn main(){if(true) a=1 else a=2 else a=3}',
           b'fn main(){if(true) a=1 else if(false)}', b'fn main(){a=[fn():int{return 1+}]}',
           b'fn main(){a=[fn():int{return 2]}', b'fn main(){a=(x:int)=>}']
    for source in bad:
        code, _, error = invoke(current, root, 'declared', source)
        if code != 1 or not error:
            raise ValueError(f'expected rejection of {source[:80]!r}')
    return {'additional_accepted': 7, 'additional_rejected': len(bad)}


def main():
    parser = ArgumentParser()
    parser.add_argument('current', type=Path)
    parser.add_argument('previous', type=Path)
    args = parser.parse_args()
    current, previous = args.current.resolve(strict=True), args.previous.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='ku-flow04-regression-') as tmp:
        root = Path(tmp)
        report = {'current': sha256(current.read_bytes()).hexdigest(),
                  'previous': sha256(previous.read_bytes()).hexdigest()}
        report.update(check_cases(root, current, previous))
        report.update(check_additional(root, current))
        print(json.dumps(report, indent=2))


if __name__ == '__main__':
    main()
