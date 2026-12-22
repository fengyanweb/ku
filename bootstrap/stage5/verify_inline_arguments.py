#!/usr/bin/env python3
"""Compare direct callback arguments in the project reader and ku-flow.

Pass a stage5 directory or ku-bootstrap executable. The HTTP files are
unmodified inputs to parsing and project checks. No listener or database
is started. A later shape rejection is reported separately from success.
"""
from argparse import ArgumentParser
import json
from pathlib import Path
import re
from subprocess import DEVNULL, run
from tempfile import TemporaryDirectory


BRACE = b'|unsupported_expression|'
LIMIT = b'inline function limit exceeded'
PARSER = b'error|bootstrap.parser.'
SHAPE = b'object field must be a scalar or nested literal'


def tools(path):
    if path.is_dir():
        path = path / 'bin' / 'ku-bootstrap'
    core = path.resolve(strict=True)
    return core, path.resolve().with_name('ku-flow')


def invoke(root, program, *args):
    p = run([program, *args], cwd=root, stdin=DEVNULL, capture_output=True, timeout=30)
    if p.returncode == 0 and not p.stderr:
        return p.stdout, b''
    if p.returncode == 1 and p.stderr and not p.stdout:
        return b'', p.stderr
    raise ValueError((program, args, p.returncode, p.stdout[:100], p.stderr[:500]))


def confirm(label, result, expected):
    output, error = result
    if (expected and expected not in error) or (not expected and error):
        raise ValueError((label, expected, error[:500], output[:100]))
    return output


def flows(root, flow, mode):
    (root / 'mode').write_text(mode, encoding='ascii')
    return invoke(root, flow)


def validate_ir(source, data, count):
    nodes = [json.loads(line) for line in data.splitlines()]
    stack = []
    spans = []
    for index, node in enumerate(nodes, 1):
        start, end = node['span']
        if index != node['id'] or not 0 <= start <= end <= len(source):
            raise ValueError(('bad node or span', node))
        fragment = source[start:end]
        fragment.decode('utf8')
        if node['text'] == '#inline':
            raise ValueError(('temporary name in IR', node))
        if node['kind'] == 'FunctionExpr':
            if (node['op'] != 'closure' or len(node['regions']) != 1
                    or not fragment.startswith(b'fn(') or not fragment.endswith(b'}')):
                raise ValueError(('lost body or span', node))
            spans.append(start)
        children = node['args'] + [v for region in node['regions'] for v in region]
        if children:
            if stack[-len(children):] != children:
                raise ValueError(('broken post-order', node))
            del stack[-len(children):]
        stack.append(index)
    starts = [m.start() for m in re.finditer(rb'\bfn\(', source)]
    if (stack != [len(nodes)] or nodes[-1]['kind'] != 'Program'
            or len(spans) != count or sorted(spans) != starts):
        raise ValueError(('missing callback', starts, spans, stack))


def verify(root, args):
    core, flow = tools(args.stage)
    old_core, old_flow = tools(args.previous) if args.previous else (None, None)
    module = root / 'module.ku'
    (root / 'modules.txt').write_bytes(b'module.ku\n')

    def project(exe):
        return invoke(root, exe, 'check-project', 'modules.txt')

    module.write_bytes(b'fn main(){println(1)}\n')
    confirm('unchanged project', project(core), None)
    for name in ('http_server', 'http_pg_async'):
        source = (args.fixtures / 'examples' / (name + '.ku')).read_bytes()
        module.write_bytes(source)
        if old_core:
            rejection = project(old_core)
            confirm(name, rejection, BRACE)
            confirm(name, rejection, b'brace expressions')
        result = project(core)
        if result[1]:
            confirm(name, result, SHAPE)
        if not args.core_only:
            declared = confirm(name, flows(root, flow, 'declared'), None)
            validate_ir(source, declared, 3)
            if old_flow:
                if declared != confirm(name, flows(root, old_flow, 'declared'), None):
                    raise ValueError((name, 'declared IR changed'))
                confirm(name, flows(root, old_flow, 'linked'), BRACE)
            linked = flows(root, flow, 'linked')
            if linked[1]:
                confirm(name, linked, SHAPE)
            else:
                validate_ir(source, linked[0], 3)
        print(name, 'project check', result[1].decode('utf8').strip() or 'accepted', flush=True)

    def many(n):
        return b'fn main(){\n' + b'use(fn(){})\n' * n + b'}\n'

    for name, source, error in [
            ('incomplete operand', b'fn main(){use(fn():int{return 1+})}', PARSER),
            ('unbalanced', b'fn main(){use(fn(){return 1)}', PARSER),
            ('over limit', many(33), LIMIT)]:
        module.write_bytes(source)
        confirm(name, project(core), error)
        if not args.core_only:
            for mode in ('declared', 'linked'):
                confirm(name, flows(root, flow, mode), error)

    if not args.core_only:
        for name, source, count in [
                ('first', b'fn main(){use(fn(n:int):int{return n+1})}', 1),
                ('subsequent', 'fn main(){app.get("雪",fn(req){return req.path})}'.encode(), 1),
                ('nested', b'fn main(){use(fn(){call(fn(){return 7})},fn(){return 8})}', 3),
                ('at limit', many(32), 32)]:
            module.write_bytes(source)
            declared = confirm(name, flows(root, flow, 'declared'), None)
            linked = confirm(name, flows(root, flow, 'linked'), None)
            validate_ir(source, linked, count)
            if linked != declared:
                raise ValueError((name, 'declared and linked callback IR differ'))
    print('callback checks passed', 'core only' if args.core_only else 'core and flow')


if __name__ == '__main__':
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--previous', type=Path)
    parser.add_argument('--fixtures', type=Path, default=Path(__file__).resolve().parents[2])
    parser.add_argument('--core-only', action='store_true')
    with TemporaryDirectory(prefix='ku-inline-') as work:
        verify(Path(work), parser.parse_args())
