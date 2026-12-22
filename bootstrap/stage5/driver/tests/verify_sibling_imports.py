"""Check proven dictionary keys in a project containing sibling source directories."""
import argparse
from pathlib import Path
import json
import tempfile

from verify_dictionary_calls import COUNT
from verify_object_growth import run


def test(root, stage, ku, cc, spec, namespace):
    module = root / 'common' / '名字.ku'
    module.parent.mkdir()
    module.write_text(COUNT)
    app = root / 'cmd/tool/main.ku'
    app.parent.mkdir(parents=True)
    local, method = ('rows', 'rows.Count') if namespace else ('{Count as CountKeys}', 'CountKeys')
    app.write_text(f'import {local} from "{spec}"\n' +
                   'fn main(){println(' + method + '(["甲","乙","甲","丙"]))}\n')
    entry = str(app.relative_to(root))
    before = app.read_bytes(), module.read_bytes()
    run(root, ku, 'check', entry)
    value = run(root, ku, 'run', entry)
    if value != b'3\n':
        raise AssertionError(value)
    stage5 = stage / 'bin/ku-stage5'
    run(root, stage5, 'check', entry, '--root', '.')
    ir = json.loads(run(root, stage5, 'ir', entry, '--root', '.'))
    expected = {entry, str(module.relative_to(root))}
    if set(ir['operations']) != expected:
        raise AssertionError(list(ir['operations']))
    generated = root / 'generated'
    run(root, stage5, 'emit-c', entry, '--root', '.', '-o', generated)
    if json.loads((generated/'link-plan.json').read_bytes()) != ir or (generated/'include/objects.h').exists():
        raise AssertionError('wrong plan or runtime dictionary')
    program = root / 'app'
    run(root, stage5, 'build', entry, '--root', '.', '--cc', cc, '-o', program)
    if before != (app.read_bytes(), module.read_bytes()):
        raise AssertionError('source changed')
    with tempfile.TemporaryDirectory() as dest:
        moved = program.rename(Path(dest) / 'demo')
        if run(Path(dest), moved) != b'3\n':
            raise AssertionError('wrong relocated output')


def rejected(stage):
    # A real file above the root must stay inaccessible even when the
    # import would lead back into the project after normalization.
    with tempfile.TemporaryDirectory() as temp:
        parent = Path(temp).resolve()
        root = parent / 'app'
        root.mkdir()
        (parent / 'outside.ku').write_text(COUNT)
        (root / 'inside.ku').write_text(COUNT)
        for target in ('../outside.ku', '../app/inside.ku'):
            text = 'import { Count } from "' + target + '"\nfn main(){println(Count(["x"]))}\n'
            (root / 'main.ku').write_text(text)
            run(root, stage / 'bin/ku-stage5', 'build', 'main.ku', '--root', '.', '-o', 'invalid',
                expected=1, contains=b'inside the project root')
            if (root / 'invalid').exists():
                raise AssertionError('published an out-of-root import')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    rejected(args.stage.resolve())
    for path in ('../../common/名字.ku', '../../common/名字', './.././../common/名字.ku'):
        for namespace in (False, True):
            with tempfile.TemporaryDirectory() as root:
                test(Path(root).resolve(), args.stage.resolve(), args.ku.resolve(), args.cc, path, namespace)
                print('matched', path, namespace, flush=True)


if __name__ == '__main__':
    main()
