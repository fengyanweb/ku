"""Check root JSON conversions in one linked program with runtime inputs."""
import argparse
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory


# Both catches and both uncaught conversions run in the same entry unit.
# The helper unwraps before returning, so a tail-call exception is insufficient.
PROGRAM = '''import { cli, json } from "std"
fn ReadText(&raw:str):str! {
    doc = json.decode(raw)?
    text = doc.as_str()?
    return ok(text)
}
fn main():null! {
    args = cli.args()?
    try {
        local = json.decode("false")?
        println(local.as_int()?)
    } catch (inner) { println(inner.message) }
    try { println(ReadText("null")?) }
    catch (outer) { println(outer.message) }
    println("before")
    first = args[0].clone()
    number = json.decode(first)?
    println(number.as_int()?)
    second = args[1].clone()
    stringValue = json.decode(second)?
    println(stringValue.as_str()?)
    println("after")
    return ok(null)
}
'''
PREFIX = b'expected int value\nexpected str value\nbefore\n'
VALUES = (('true', 'bool'), ('null', 'null'), ('1.0', 'float'), ('-0.0', 'float'),
          ('[1]', 'array'), ('{"n":1}', 'object'), ('"abc"', 'str'), ('7', 'int'))


def cases():
    yield ('-7', '"中文"'), PREFIX + '-7\n中文\nafter\n'.encode(), None, None
    for raw, tag in VALUES:
        if tag != 'int':
            yield (raw, '"unused"'), PREFIX, 'int', tag
        if tag != 'str':
            yield ('42', raw), PREFIX + b'42\n', 'str', tag


def build(root, tool, binary, *flags):
    run = subprocess.run([tool, 'build', 'main.ku', *flags, '-o', binary], cwd=root,
                         stdin=subprocess.DEVNULL, capture_output=True, timeout=90)
    if run.returncode or run.stderr or not binary.is_file():
        raise AssertionError((tool, run.returncode, run.stdout[:300], run.stderr[:500]))


def verify(root, stage, ku, cc):
    source = root / 'main.ku'
    source.write_text(PROGRAM, encoding='utf-8')
    native, linked = root / 'native', root / 'linked'
    build(root, ku, native, '--release', '--offline')
    build(root, stage / 'bin/ku-stage5', linked, '--cc', cc)
    source.unlink()
    count = 0
    for inputs, output, target, tag in cases():
        for binary in (native, linked):
            error = b''
            if target:
                # Stage 0 uses short messages even on an uncaught error.
                detail = f', got {tag}' if binary == linked else ''
                error = f'expected {target} value{detail}\n'.encode()
            result = subprocess.run([binary, *inputs], cwd=root, stdin=subprocess.DEVNULL,
                                    capture_output=True, timeout=10)
            actual = result.returncode, result.stdout, result.stderr
            expected = int(bool(error)), output, error
            if actual != expected:
                raise AssertionError((binary.name, inputs, expected, actual))
        count += 1
    print(f'PASS {count} input pairs, entry catch, cross-function catch and root diagnostics')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', required=True, type=Path)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    with TemporaryDirectory(prefix='ku-root-json-') as directory:
        verify(Path(directory).resolve(), args.stage.resolve(strict=True),
               args.ku.resolve(strict=True), args.cc)
