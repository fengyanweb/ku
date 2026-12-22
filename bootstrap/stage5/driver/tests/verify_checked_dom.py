"""Check the original JSON example, short circuiting and closed error handlers."""
import argparse
import hashlib
from pathlib import Path
import tempfile

from verify_object_growth import run


# The interpreter prefixes the parse diagnostic. Stage 0 C11 and both
# independent builds must retain the native text and the UTF-8 byte offset.
ORIGINAL_SHA = 'adf45619c2bd116b4a811beb74777aff5d56430e9595677e74216188662c4439'
PREFIX = (
    r'{"absent":null,"active":true,"count":7,"embedded_nul":"left\u0000right",'
    r'"escaped":"引号\"反斜杠\\换行\n","name":"中文😀","nested":{"numbers":[[1,2],[3]]},"ratio":1.5}'
    '\nroundtrip ok\njson/parse_error\n'
).encode('utf-8')
OFFSET = b'expected json value at byte 7\n'
INTERPRETER = PREFIX + b'json parse failed: ' + OFFSET
C11 = PREFIX + OFFSET


def program(body):
    return ('import json from "std.json"\nfn main():null! {\n' + body +
            '\nreturn ok(null)\n}\n').encode('utf-8')


def boolean(body):
    return program(r'doc=json.decode("{\"n\":2}")?' + '\n' + body)


def lookup(receiver='v', declaration='', kind='KuValue', bind='', arg='d', view=True, short=False):
    mode = '&' if view else ''
    guard = 'true || ' if short else ''
    return ('import json from "std.json"\n' + declaration + '\n'
            f'fn read({mode}v:{kind}):int! {{return ok({receiver}["n"]?.as_int()?)}}\n'
            + r'fn main():null! {d=json.decode("{\"n\":2}")? '
            + f'{bind} println({guard}read({arg})?==2) return ok(null)}}\n').encode()


def cases(sources):
    yield 'owned-copy', lookup('v.clone()'), None
    yield 'owned-parameter', lookup(bind='x=d', arg='x', view=False), None
    original = (sources / 'examples/json.ku').read_bytes()
    if hashlib.sha256(original).hexdigest() != ORIGINAL_SHA:
        raise AssertionError('review the changed examples/json.ku and its two reference captures')
    yield 'original', original, None
    yield 'stringify-nul', program(r'''
        v=json.decode("\"x\\u0000中\"")?
        raw=v.as_str()?
        text=json.stringify(raw)?
        println(raw.byte_len())
        println(raw.contains("中"))
        println(!raw.contains("missing"))
        if (!text.contains("\\u0000") || json.encode(raw)? != text) { panic("lost NUL") }
        println(text)
    '''), None
    yield 'skip-or', boolean('println(doc["n"]?.as_int()? == 2 || doc["missing"]?.as_int()? == 0)'), None
    yield 'skip-and', boolean('println(doc["n"]?.as_int()? != 2 && doc["missing"]?.as_int()? == 0)'), None
    for name, left in [('evaluate-or', '!= 2 ||'), ('evaluate-and', '== 2 &&')]:
        yield name, boolean('println("before") println(doc["n"]?.as_int()? ' + left +
                            ' doc["missing"]?.as_int()? == 0) println("after")'), b'missing object key: missing\n'
    yield 'try-success', program('try { json.decode("[]")? } catch (e) { println(e.code) } println("done")'), None
    yield 'try-failure', program('try { json.decode("[0,x]")? } catch (e) { println(e.code) } println("done")'), None


OUTPUT = {
    'owned-copy': b'true\n',
    'owned-parameter': b'true\n',
    'stringify-nul': '5\ntrue\ntrue\n"x\\u0000中"\n'.encode('utf-8'),
    'skip-or': b'true\n',
    'skip-and': b'false\n',
    'evaluate-or': b'before\n',
    'evaluate-and': b'before\n',
    'try-success': b'done\n',
    'try-failure': b'parse_error\ndone\n',
}


REJECT = {
    'borrow-direct': lookup(),
    'borrow-box': lookup('v.data', 'struct Box { data:KuValue }', 'Box', 'b=Box{data:d}', 'b'),
    'borrow-heap': lookup(bind='o={inner:d} e=o["inner"]?', arg='e'),
    'borrow-short': lookup(short=True),
    'borrow-array': lookup('v[0]', kind='[KuValue]', bind='b=[d]', arg='b'),
    # The standard namespace must have its declared name (E0605).
    'wrong-namespace': b'import j from "std.json"\nfn main():null! {\n\n        v=j.decode("\\"x\\\\u0000\xe4\xb8\xad\\"")?\n        raw=v.as_str()?\n        text=j.stringify(raw)?\n        println(raw.byte_len())\n        println(raw.contains("\xe4\xb8\xad"))\n        println(!raw.contains("missing"))\n        if (!text.contains("\\\\u0000") || j.encode(raw)? != text) { panic("lost NUL") }\n        println(text)\n    \nreturn ok(null)\n}\n',
    'not-int': boolean('println(!doc["n"]?.as_int()?)'),
    'skipped-or-int': boolean('println(true || doc["n"]?.as_int()?)'),
    'skipped-and-text': boolean('println(false && json.stringify(doc)?)'),
    'skipped-unknown': boolean('println(true || unknown == 1)'),
    'unreached-catch': program('try { json.decode("[]")? } catch (e) { println(e.nonexistent) }'),
}


def verify(root, stage, ku, cc, name, source, error):
    entry = root / 'main.ku'
    entry.write_bytes(source)
    if name in REJECT:
        reason = b'fallible object lookup' if name.startswith('borrow-') else None
        for compiler in (ku, stage):
            run(root, compiler, 'check', entry, expected=1, contains=reason)
        invalid = root / 'invalid'
        run(root, stage, 'build', entry, '--cc', cc, '-o', invalid, expected=1, contains=reason)
        if invalid.exists():
            raise AssertionError((name, 'invalid source was linked'))
        return

    for compiler in (ku, stage):
        run(root, compiler, 'check', entry)
    status = int(error is not None)
    reason = b'code: missing_key, domain: object, message: missing object key: missing }' if error else None
    interpreted = run(root, ku, 'run', entry, expected=status, contains=reason)
    expected = INTERPRETER if name == 'original' else OUTPUT[name]
    if interpreted != expected:
        raise AssertionError((name, 'interpreter', interpreted, expected))

    reference = root / 'reference'
    independent = root / 'independent'
    instrumented = root / 'instrumented'
    run(root, ku, 'build', entry, '--offline', '--release', '-o', reference)
    run(root, stage, 'build', entry, '--cc', cc, '-o', independent)
    out = root / 'out'
    run(root, stage, 'emit-c', entry, '-o', out)
    run(root, cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
        '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', out / 'include',
        *sorted(out.glob('provider-*/unit.c')), '-o', instrumented)
    if entry.read_bytes() != source:
        raise AssertionError((name, 'source changed'))
    entry.unlink()
    dest = root / '独立 程序'
    dest.mkdir()
    native = C11 if name == 'original' else expected
    for binary in (reference, independent, instrumented):
        moved = binary.rename(dest / binary.name)
        observed = run(dest, moved, expected=status, error=error)
        if observed != native:
            raise AssertionError((name, binary.name, observed, native))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', required=True, type=Path)
    parser.add_argument('--sources', type=Path, default=Path(__file__).resolve().parents[4])
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    good = list(cases(args.sources.resolve()))
    for name, source, error in good + [(k, v, None) for k, v in REJECT.items()]:
        with tempfile.TemporaryDirectory(prefix='ku-checked-dom-') as tmp:
            verify(Path(tmp).resolve(), args.stage.resolve() / 'bin/ku-stage5',
                   args.ku.resolve(), args.cc, name, source, error)
        print('reject' if name in REJECT else 'match', name, flush=True)
    print(f'PASS {len(good)} executable and {len(REJECT)} rejected programs')
