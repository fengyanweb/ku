#!/usr/bin/env python3
"""Verify explicitly cloned KuValue arguments, scoped cleanup and retained input."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_finally_call import binaries, run
from verify_int_iteration import emit


PROGRAM = r'''fn Title(row: KuValue):str! {
    return ok(row["title"]?.as_str()?)
}
fn Save(row: KuValue, suffix: str):str! {
    return ok(Title(row)? + suffix)
}
fn Fail(bad:bool):str! {
    if (bad) fail "stopped"
    return ok("!")
}
fn Forward(&row: KuValue):str! {
    return Title(row.clone())
}
fn Repeat(row: KuValue):null! {
    for i in 3 {
        println(Title(row.clone())?)
    }
    println(Title(row)?)
    return ok(null)
}
fn Trial(bad:bool):null! {
    row = json.decode("{\"title\":\"Ku\",\"items\":[null,[],{\"a\":[\"xyz\"]}]}")?
    println(Save(row.clone(), Fail(bad)?)?)
    println(Forward(row)?)
    Repeat(row)?
    return ok(null)
}
fn main():null! {
    Trial(false)?
    try { Trial(true)? }
    catch (err) { println(err.message) }
    Trial(false)?
    return ok(null)
}
'''
ONE = b'Ku!\n' + b'Ku\n' * 5
STABLE = '''fn Copy(&source:str):str { return source.clone() }
fn Show(value: KuValue):str! { return json.encode(value) }
'''
MIXED = '''fn Both(value: KuValue, suffix: str):str! {
    return ok(Title(value.clone())? + suffix.clone())
}
'''
MOVED = '''fn Done(row: KuValue):null! {
    println(Title(row)?)
    println(Title(row.clone())?)
    return ok(null)
}
'''

# Reuse the installed, instrumented allocator harness. Fail every allocation
# of the entire root copy, then keep using the original after dropping it.
FAILURES = r'''
    KuLJValue duplicate = {0};
    attempts = 0;
    assert(ku_lj_value_try_clone(owner, &duplicate));
    size_t allocations = attempts;
    assert(allocations > 3 && live > before);
    ku_lj_value_drop(&duplicate);
    assert(live == before);
    for (size_t k = 1; k <= allocations; ++k) {
        attempts = 0;
        deny_at = k;
        assert(!ku_lj_value_try_clone(owner, &duplicate));
        deny_at = 0;
        assert(duplicate.tag == KU_LJ_NULL && live == before);
        ku_lj_value_drop(&duplicate);
        assert(ku_lj_value_try_clone(owner, &duplicate));
        ku_lj_value_drop(&duplicate);
        assert(live == before);
    }
'''


def failures(root, args):
    runtime = args.stage / 'bootstrap/stage5/runtime'
    fixture = Path(__file__).resolve().with_name('verify_json_index.c').read_text()
    mark = '    clone_failures(owner);'
    if fixture.count(mark) != 1:
        raise AssertionError('allocator harness has changed')
    src = root/'whole-value.c'
    src.write_text(fixture.replace(mark, mark + '\n' + FAILURES))
    flags = ['-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror']
    if args.sanitize:
        flags += ['-fsanitize=address,undefined', '-fno-sanitize-recover=all']
    run(root, args.cc, *flags, '-I', runtime, src, '-o', root/'failpoints')
    run(root, root/'failpoints', seconds=10)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    parser.add_argument('--sanitize', action='store_true')
    args = parser.parse_args()
    for key in ('previous', 'stage', 'ku'):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    tool = args.stage / 'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-json-clone-') as folder:
        root = Path(folder)
        src = root/'main.ku'
        (root/'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(STABLE)
        for name in ('Copy', 'Show'):
            if emit(root, tool, name) != emit(root, args.previous, name):
                raise AssertionError((name, 'existing code changed'))
        src.write_text(PROGRAM)
        emit(root, args.previous, 'Trial', 'unsupported_linked_clone')
        for name in ('Forward', 'Trial', 'Repeat'):
            _, code = emit(root, tool, name)
            if code.count(b'if (!ku_lj_value_try_clone(') != 1:
                raise AssertionError((name, 'missing or repeated deep clone'))
            if b'ku_linked_clone_string(' in code or b'ku_lj_value_drop(&t' not in code:
                raise AssertionError((name, 'unexpected string helper or missing temporary cleanup'))
            if name == 'Forward' and b'ku_lj_value_drop(&a0)' in code:
                raise AssertionError('borrowed input was dropped')
        src.write_text(PROGRAM + MIXED)
        _, code = emit(root, tool, 'Both')
        for call in (b'if (!ku_lj_value_try_clone(', b'if (!ku_linked_clone_string('):
            if call not in code:
                raise AssertionError(('missing mixed clone helper', call))
        src.write_text(PROGRAM + MOVED)
        emit(root, tool, 'Done', 'unavailable_linked_binding')
        src.write_text(PROGRAM.replace('Title(row.clone())', 'Title(row)', 1))
        emit(root, tool, 'Forward', 'linked_argument_type')
        failures(root, args)
        binaries(root, args, PROGRAM, ONE + b'stopped\n' + ONE)
        print('owned and borrowed JSON clone, repeats, OOM, handoff, rejected move, unwind and reuse checked')


if __name__ == '__main__':
    main()
