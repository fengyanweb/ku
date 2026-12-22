"""Never drop unchecked code, bind a shadowed ok, or mutate a live exit edge."""
import argparse
import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

sys.dont_write_bytecode = True
BASE = '''fn Example():null! {
    fail "original"
}
fn main():null! {
    try { Example()? } catch(issue) { println(issue.message) }
    return ok(null)
}
'''


def variant(body):
    return BASE.replace('fail "original"', 'fail "original"\n    ' + body)


def canonical_emission(pair):
    # The export id is assigned after parsing the function body.
    plan, code = pair
    info = json.loads(plan)
    export = info['export']
    ident = export.pop('node')
    symbol = export.pop('symbol')
    assert export['source_name'] == 'Example' and symbol == f'ku_linked_null_{ident}'
    definition = f'KuBootstrapResultNull {symbol}(void) {{'.encode()
    assert code.count(definition) == 1
    return info, code.replace(definition, b'KuBootstrapResultNull Example(void) {')


def main():
    if not __debug__:
        raise SystemExit("assertions required")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--previous', type=Path, required=True)
    parser.add_argument('--helpers', type=Path, default=Path(__file__).resolve().parent)
    args = parser.parse_args()
    sys.path.insert(0, str(args.helpers.resolve(strict=True)))
    from verify_int_iteration import emit
    old = args.previous.resolve(strict=True)
    new = args.stage.resolve(strict=True) / 'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-failure-tail-') as tmp:
        root = Path(tmp)
        src = root/'main.ku'
        (root/'modules.txt').write_text('main.ku\n')
        src.write_text(BASE)
        prior = emit(root, old, 'Example')
        assert prior == emit(root, new, 'Example')
        src.write_text(variant('return ok(null)'))
        emit(root, old, 'Example', 'unsupported_linked_terminal')
        assert canonical_emission(emit(root, new, 'Example')) == canonical_emission(prior), 'dead code entered the live C'
        def refused(contents, code):
            src.write_text(contents)
            emit(root, old, 'Example', code)
            emit(root, new, 'Example', code)

        for line in ('return ok(2)', 'return ok("x")'):
            refused(variant(line), 'return_type')
        for line in ('return missing(null)', 'return ok(null, null)',
                     'return ok(null)\n    return ok(null)', 'println(7)', 'fail "other"'):
            refused(variant(line), 'unsupported_linked_terminal')
        tail = variant('return ok(null)')
        refused(tail.replace('Example():null!', 'Example():int!'), 'return_type')
        shadowed = tail.replace('Example():null!', 'Example(ok:int):null!').replace(
            'Example()?', 'Example(1)?')
        refused(shadowed, 'unsupported_linked_terminal')
        print('inert return produces no C, existing failure unchanged, nine invalid tails rejected')


if __name__ == '__main__':
    main()
