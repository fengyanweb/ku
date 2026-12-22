"""Closed JSON encoding without a decoding operation or a running HTTP/PG service.

The two project expressions are unchanged slices, placed into separate codec
consumers. These cases must not be counted as complete service executions.
"""
import argparse
from pathlib import Path
import tempfile

from verify_object_growth import run
from verify_typed_json import verify


NAMESPACE = b'import json from "std.json"'
SHORTHAND = b'import "std.json"'
NAMED = b'import { json } from "std"'


def program(body, preamble=NAMESPACE):
    source = preamble + b'\nfn main():null! {\n' + body + b'\nreturn ok(null)\n}\n'
    if b'decode' in source:
        raise ValueError('encode-only fixture contains a decoder')
    return source


def literal(path, before, after):
    source = path.read_bytes()
    if source.count(before) != 1:
        raise ValueError(f'changed expression anchor in {path}')
    tail = source.split(before, 1)[1]
    part, marker, _ = tail.partition(after)
    if not marker or not part.startswith(b'{') or not part.endswith(b'}'):
        raise ValueError(f'missing object boundary in {path}')
    return part


def valid(sources):
    server = sources / 'examples/http_server.ku'
    index = literal(server, b'fn index() {\n    return http.json(', b')\n}')
    yield 'http-value', program(b'println(json.encode(' + index + b')?)')
    pg = sources / 'examples/http_pg_async.ku'
    config = literal(pg, b'db_client = pg.client(', b')?\n    app = http.service()')
    yield 'pg-options', program(b'conninfo="opaque fixture"\nprintln(json.stringify(' + config + b')?)', SHORTHAND)
    yield 'sorted-keys', program(
        'p={z:["雪","海"],a:{ok:true,name:"line\\n\\\\"}}\n'
        'println(json.encode(p)?)\nprintln(json.stringify(p)?)'.encode(), NAMED)
    yield 'array', program(b'println(json.encode({matrix:[[1,2],[3]],label:"test"})?)', SHORTHAND)
    yield 'escape', program(b'println(json.encode(json.stringify({flags:[true,false]})?)?)')
    yield 'deep', program(b'println(json.stringify({data:{values:[1,2],name:"test"},ok:true})?)')


def invalid():
    # Project import identity has to survive retry after a layout rejection.
    yield 'renamed', program(b'println(other.encode({data:[1]})?)',
                             b'import other from "std.json"'), b'must be imported', None
    yield 'shadow', program(b'json="hidden"\nprintln(json.encode({data:[1]})?)'), b'E0301', None
    yield 'wrong-arity', program(b'println(json.encode({data:[1]},7)?)'), None, b'expected a single JSON argument'
    yield 'moved', program(b'x="value"\ny=x\nprintln(json.encode({data:[x]})?)'), b'E0901', b'use after move'
    yield 'unbound', program(b'println(other.encode({data:[1]})?)'), None, None


def verify_reject(root, stage, ku, cc, source, reference_error, stage_error):
    entry = root / 'main.ku'
    output = root / 'invalid'
    entry.write_bytes(source)
    run(root, ku, 'check', entry, expected=1, contains=reference_error)
    run(root, stage, 'check', entry, expected=1, contains=stage_error)
    run(root, stage, 'build', entry, '--cc', cc, '-o', output, expected=1, contains=stage_error)
    if output.exists() or output.is_symlink() or entry.read_bytes() != source:
        raise AssertionError('invalid program was published or source was changed')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('stage', type=Path, help='new ku-stage5 executable')
    p.add_argument('ku', type=Path, help='reference ku executable')
    p.add_argument('sources', type=Path, help='source checkout containing examples')
    p.add_argument('--previous', type=Path, help='old ku-stage5 executable')
    p.add_argument('--cc', default='cc')
    args = p.parse_args()
    stage = args.stage.resolve(strict=True)
    ku = args.ku.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='ku-json-only-') as directory:
        base = Path(directory).resolve()
        for name, source in valid(args.sources):
            root = base / name
            root.mkdir()
            if name == 'http-value' and args.previous:
                entry = root / 'main.ku'
                entry.write_bytes(source)
                run(root, args.previous.resolve(strict=True), 'check', entry, expected=1,
                    contains=b'expected a single checked JSON entry and optional CLI import')
            verify(root, stage, ku, args.cc, 'encode-only-' + name, source, None)
            print('accepted', name, flush=True)
        for name, source, ref, actual in invalid():
            root = base / name
            root.mkdir()
            verify_reject(root, stage, ku, args.cc, source, ref, actual)
            print('rejected', name, flush=True)


if __name__ == '__main__':
    main()
