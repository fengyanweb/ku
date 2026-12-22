#!/usr/bin/env python3
"""Compare linked lower() with native Ku, including all emitted Unicode tables."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile


PROGRAM = '''import { cli, string } from "std"
fn main(): null! {
    args = cli.args()?
    suffix = ".srt"
    i = 0
    while (i < args.len()) {
        name = args[i].clone()
        if (name.lower().ends_with(suffix) && name.len() > 4) {
            println(name)
        }
        original = string.lower(name)
        println(original)
        println(args[i].lower())
        println(name)
        i += 1
    }
    return ok(null)
}
'''

# The CLI can pass empty strings, non-BMP text and combining marks intact.
# Do not use Python's Unicode version as the oracle.
CASES = [
    ("", ""), ("Σ", "σ"), ("AΣ", "aς"), ("AΣA", "aσa"),
    ("AΣ\u0345", "aς\u0345"), ("AΣ\u0301A", "aσ\u0301a"),
    ("İ", "i\u0307"), ("𐐀", "𐐨"), (".SRT", ".srt"),
    ("节目Ä.SrT", "节目ä.srt"), ("ΑΘΗΝΑ.VTT", "αθηνα.vtt"),
]


def run(command, cwd, reject=False):
    result = subprocess.run(command, cwd=cwd, stdin=subprocess.DEVNULL, capture_output=True, timeout=90)
    if reject:
        if result.returncode not in (1, 2) or not result.stderr:
            raise ValueError(f'expected a diagnostic from {command[0]}: {result}')
    elif result.returncode or result.stderr:
        raise ValueError(f'{command[0]}: exit={result.returncode} {result.stderr[:500]!r}')
    return result.stdout


def reference_header(native):
    # The only edits to the native section are dropping the unused upper()
    # entry point and splitting a line to avoid GCC -Wmisleading-indentation.
    marker = b'/* Rust Unicode '
    label = native[native.index(marker):].splitlines(keepends=True)[0]
    start = native.index(b'static const KuUnicodeRange ku_unicode_context[]=')
    end = native.index(b'static KuString ku_string_unicode_upper(', start)
    return label + native[start:end].replace(b'if(kind==1u)continue;followed=kind==2u;break;',
                                              b'if(kind==1u)continue;\n          followed=kind==2u;break;')


def verify(ku, stage, cc, root):
    app = root / 'main.ku'
    app.write_text(PROGRAM, encoding='utf8')
    launcher = stage / 'bin/ku-stage5'
    binary = root / 'native'
    stdout = run([ku, 'build', app, '--release', '--offline', '-o', binary], root)
    emitted, = [s.removeprefix('native c ok: ') for s in stdout.decode().splitlines()
                if s.startswith('native c ok: ')]
    native = (root / emitted).read_bytes().replace(b'\r\n', b'\n')
    out = root / 'portable'
    run([launcher, 'emit-c', app, '-o', out], root)
    plan = json.loads((out / 'link-plan.json').read_bytes())
    providers = [p['unit'] for p in plan['providers'] if 'builtin' in p['unit']]
    matches = [p for p in providers if p['builtin'][0] == 'std/string.ku']
    if matches != [{'builtin': ['std/string.ku', 15], 'symbol': 'KuBootstrapStringLower'}]:
        raise ValueError(f'unexpected provider set {providers}')
    header = (out / 'include/unicode_lower.h').read_bytes().replace(b'\r\n', b'\n')
    base = (out / 'include/c_string_unicode_base.c').read_bytes().replace(b'\r\n', b'\n')
    if not base or base not in native or header != reference_header(native):
        raise ValueError('Unicode base, mapping tables or transformation differ from current native Ku')
    sanitized = root / 'sanitized'
    run([cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
         '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', out / 'include',
         *sorted(out.glob('provider-*/unit.c')), '-o', sanitized], root)
    program = root / 'stage5'
    run([launcher, 'build', app, '-o', program], root)
    expected = []
    for text, lower in CASES:
        if lower.endswith('.srt') and len(text) > 4:
            expected.append(text)
        expected.extend([lower, lower, text])
    args = [text for text, _ in CASES]
    for path in (binary, program, sanitized):
        result = run([path, *args], root)
        if result != ('\n'.join(expected) + '\n').encode():
            raise ValueError(f'{path} produced unexpected output {result!r}')
    untouched = root / 'trim'
    app.write_text('fn main(){ s=" a " println(s.trim()) }\n', encoding='utf8')
    run([launcher, 'emit-c', app, '-o', untouched], root)
    if ((untouched / 'include/unicode_lower.h').exists()
            or b'KuBootstrapStringLower' in (untouched / 'link-plan.json').read_bytes()):
        raise ValueError('lower provider leaked into a program using only trim')
    for invalid in [
        'fn main(){ a=3 println(a.lower()) }',
        'fn main(){ a="test" println(a.lower(1)) }',
        'fn main(){ a="test" b=a println(a.lower()) println(b) }',
        'import "std.fs"\nfn main(){ a=fs.lower("test") println(a) }',
        'import "std.string"\nfn main(){ a=string.lower(1) println(a) }',
        'fn main():null!{ a="test" b=a.lower()? println(b) return ok(null) }',
    ]:
        app.write_text(invalid + '\n', encoding='utf8')
        run([launcher, 'check', app], root, reject=True)
        bad = root / 'rejected'
        run([launcher, 'build', app, '-o', bad], root, reject=True)
        if bad.exists():
            raise ValueError('invalid source produced a binary')
    print('PASS native Unicode tables, borrowed receiver, loop cleanup, checked errors and on-demand linking')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        verify(args.ku.resolve(strict=True), args.stage.resolve(strict=True), args.cc, Path(directory).resolve())
