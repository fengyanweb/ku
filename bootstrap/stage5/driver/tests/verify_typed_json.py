"""Compare the original typed JSON example and independent checked JSON programs."""
import argparse
import json
from pathlib import Path
import tempfile

from verify_object_growth import run


def program(raw, body, declarations=''):
    # Quote the source spelling only. Preserve duplicate keys and escapes for Ku.
    literal = json.dumps(raw, ensure_ascii=False)
    return ('import json from "std.json"\n' + declarations + '\nfn main():null! {\n'
            '  value=json.decode(' + literal + ')?\n' + body +
            '\n  return ok(null)\n}\n').encode('utf-8')


# Keep the original token spelling: reserializing the input before projection
# can change an integral float to an integer, including either sign of zero.
# Each row gives the document, expression prefix, receiver, target and actual tag.
MISMATCH = {
    'float-raw': ('1.0', '', 'value', 'int', 'float'),
    'float-one': ('{"n":1.0}', 'x=value["n"]?', 'x', 'int', 'float'),
    'float-array': ('[1.0]', 'x=value[0]?', 'x', 'int', 'float'),
    'float-nested': ('[[],[2,[1.0]]]', 'x=value[1]?[1]?[0]?', 'x', 'int', 'float'),
    'float-take': ('{"data":{"n":-0.0}}', 'a=value.take("data")? x=a.take("n")?', 'x', 'int', 'float'),
    'float-exp': ('1e100', '', 'value', 'int', 'float'),
    'float-exp-field': ('{"n":2E+0}', 'x=value["n"]?', 'x', 'int', 'float'),
    'number': ('1.25', '', 'value', 'str', 'float'),
    'array': ('[]', '', 'value', 'int', 'array'),
    'map': ('{}', '', 'value', 'str', 'object'),
}


def cases(sources):
    yield 'original', (sources / 'examples/json_typed.ku').read_bytes(), None
    yield 'other-layout', program(
        r'{"n":1,"n":41,"tag":"汉字\n🙂","sub":{"b":[true,{"v":null}],"a":"quote\""}}',
        """
        count=value["n"]?.as_int()?
        label=value["tag"]?.as_str()?
        key="sub"
        child=value.take(key)?
        println(key)
        packet=Packet{title:label,inner:child,total:count+1}
        text=json.encode(packet)?
        println(text)
        if (json.encode(packet)? != text) { panic("second encoding changed") }
        decoded=json.decode(text)?
        println(decoded["title"]?.as_str()?)
        if (decoded["total"]?.as_int()? != 42) { panic("wrong total") }
        """, 'struct Packet { inner:KuValue, total:int, title:str }'), None
    yield 'independent-read', program(
        r'{"payload":{"words":["first","下一个"],"v":3}}',
        """
        saved=value["payload"]?
        owned=value.take("payload")?
        println(owned["v"]?.as_int()?)
        println(saved["words"]?[1]?.as_str()?)
        println(json.encode(saved)?)
        println(json.encode(owned)?)
        """), None
    # An always-skipped panic or an error raised by the compiler would both
    # miss these observable effects. The native reference supplies stdout.
    yield 'guard-fires', program(
        '{"n":4}', 'println("before") if (value["n"]?.as_int()? != 5) '
        '{ panic("guard fired") } println("after")'), b'guard fired\n'
    yield 'missing-take', program(
        '{"n":1}', 'println("before") child=value.take("missing")? '
        'println(json.encode(child)?)'), b'missing object key: missing\n'
    yield 'integer-min', program('-9223372036854775808', 'println(value.as_int()?)'), None
    yield 'nested-encode', program(
        r'{"items":[[],[1.0,-0.0,2e0],{"k":"中文\n\""}]}',
        'items=value.take("items")? println(json.encode(items)?) '
        'println(json.encode(json.encode(items)?)?)'), None
    for name, (raw, prefix, receiver, target, tag) in MISMATCH.items():
        body = f'println("before") {prefix} println({receiver}.as_{target}()?) println("after")'
        yield name, program(raw, body), f'expected {target} value, got {tag}\n'.encode()


REJECT = {
    'after-take': program('{"n":1}', 'child=value.take("n")? println(child.as_int()?) '
                          'println(value["n"]?.as_int()?)'),
    'after-conversion': program('{"n":2}', 'v=value["n"]? println(v.as_int()?) println(v.as_int()?)'),
    'after-transfer': program('{"data":{}}', 'item=value.take("data")? boxed=Box{data:item} '
                              'println(json.encode(boxed)?) println(json.encode(item)?)',
                              'struct Box { data:KuValue }'),
}


# A closed JSON call must not make an unrelated binding error eligible
# for any other specialization. Check the reported cause and failed publish.
INVALID = {
    'hidden-import': ('json="s" n=value.take("n")? println(n.as_int()?) println(json.decode("1")?)',
                      b'E0301', b'shadowed_linked_dependency'),
    'wrong-receiver': ('n=value.take("n")? other=1 println(other.as_int()?)',
                       b'E0001', b'unknown field as_int'),
    'not-callable': ('n=value.take("n")? println(n.as_int()?) f=4 println(f())',
                     b'E0001', b'expected a callable value'),
    'take-again': ('n=value.take("n")? println(value.take("n")?.as_int()?)',
                   b'E0901', b'use after move'),
}


def verify_invalid(root, stage, ku, cc, body, reference_error, stage_error):
    entry = root / 'main.ku'
    source = program('{"n":1}', body)
    entry.write_bytes(source)
    run(root, ku, 'check', entry, expected=1, contains=reference_error)
    run(root, stage, 'check', entry, expected=1, contains=stage_error)
    output = root / 'invalid'
    run(root, stage, 'build', entry, '--cc', cc, '-o', output,
        expected=1, contains=stage_error)
    if output.exists() or entry.read_bytes() != source:
        raise AssertionError('invalid build changed source or published output')


def verify(root, stage, ku, cc, name, source, error):
    entry = root / 'main.ku'
    entry.write_bytes(source)
    if name in REJECT:
        run(root, ku, 'check', entry, expected=1, contains=b'E0901')
        run(root, stage, 'check', entry, expected=1, contains=b'use after move')
        invalid = root / 'invalid'
        run(root, stage, 'build', entry, '--cc', cc, '-o', invalid,
            expected=1, contains=b'use after move')
        if invalid.exists():
            raise AssertionError((name, 'published invalid output'))
        return

    run(root, ku, 'check', entry)
    run(root, stage, 'check', entry)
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
    interpreted = run(root, ku, 'run', entry) if error is None else None
    if name in MISMATCH:
        detail = b'code: type_mismatch, domain: value, message: ' + error.rstrip(b'\n') + b' }'
        interpreted = run(root, ku, 'run', entry, expected=1, contains=detail)
    if entry.read_bytes() != source:
        raise AssertionError((name, 'source changed'))
    entry.unlink()
    dest = root / '独立 程序'
    dest.mkdir()

    def execute(binary):
        program_path = binary.rename(dest / binary.name)
        diagnostic = error
        if binary == reference and name in MISMATCH:
            # Stage0 native omits the actual tag. Do not relax either backend's
            # contract or remove the tag from the independent compiler's output.
            target = MISMATCH[name][3]
            diagnostic = f'expected {target} value\n'.encode()
        return run(dest, program_path, expected=int(error is not None), error=diagnostic)

    expected = execute(reference)
    if interpreted is not None and interpreted != expected:
        raise AssertionError((name, 'interpreter vs native', interpreted, expected))
    if error is not None and expected != b'before\n':
        raise AssertionError((name, 'wrong error ordering', expected))
    for binary in (independent, instrumented):
        actual = execute(binary)
        if actual != expected:
            raise AssertionError((name, binary.name, actual, expected))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', required=True, type=Path)
    parser.add_argument('--sources', type=Path, default=Path(__file__).resolve().parents[4])
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    good = list(cases(args.sources.resolve()))
    for name, source, error in good + [(k, v, None) for k, v in REJECT.items()]:
        with tempfile.TemporaryDirectory(prefix='ku-typed-json-') as tmp:
            verify(Path(tmp).resolve(), args.stage.resolve() / 'bin/ku-stage5',
                   args.ku.resolve(), args.cc, name, source, error)
        print('reject' if name in REJECT else 'match', name, flush=True)
    print(f'PASS {len(good)} executable and {len(REJECT)} ownership rejection cases')
    for name, case in INVALID.items():
        with tempfile.TemporaryDirectory(prefix='ku-json-invalid-') as tmp:
            verify_invalid(Path(tmp).resolve(), args.stage.resolve() / 'bin/ku-stage5',
                           args.ku.resolve(), args.cc, *case)
        print('reject', name, flush=True)
    print(f'PASS {len(INVALID)} dispatch rejection cases')
