"""Regress signed JSON literals and import scope in the independent driver."""
from argparse import ArgumentParser
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_encode_only import program, verify_reject
from verify_typed_json import verify
from verify_object_growth import run


def candidates(area):
    if area == 'numbers':
        yield 'signed-int', program(b'println(json.encode({values:[-1,-2,-0]})?)')
        yield 'signed-float', program(b'println(json.stringify({values:[-2.5,-0.0,1.25]})?)')
        yield 'decimal', program(b'println(json.encode({values:[001.5,000.125,0.0,-00.5]})?)')
        yield 'signed-nested', program(b'n=-9223372036854775807\n'
            b'println(json.encode({rows:[n,n + -1]})?)')
    else:
        yield 'parameter', program(b'println(json.encode({values:[id(7)]})?)',
            b'import json from "std.json"\nfn id(json:int):int{return json}')
        yield 'helper', program(b'println(json.stringify({values:[value()]})?)',
            b'import {json} from "std"\nfn value():int{json=9 return json}')
        yield 'destructure', program(b'println(json.encode({values:[value()]})?)',
            b'import "std.json"\nfn value():int{{v:json}={v:11} return json}')


def invalid(area):
    if area == 'numbers':
        yield 'wrong-type', program(b'println(json.encode({values:[-"5"]})?)')
        yield 'moved', program(b'a=[-7]\nb=a\nprintln(json.stringify({values:a})?)')
    else:
        yield 'shadow', program(b'json="x"\nprintln(json.encode({values:[1]})?)')
        yield 'hidden-local', program(b'{k:json}={k:3}\nprintln(json.stringify({values:[1]})?)')


def main():
    ap = ArgumentParser(description=__doc__)
    ap.add_argument('stage', type=Path)
    ap.add_argument('ku', type=Path)
    ap.add_argument('--previous', type=Path, help='encode-only driver before either correction')
    ap.add_argument('--area', choices=['numbers', 'scope', 'both'], default='both')
    ap.add_argument('--cc', default='cc')
    args = ap.parse_args()
    stage, ku = args.stage.resolve(strict=True), args.ku.resolve(strict=True)
    with TemporaryDirectory(prefix='ku-encoding-') as temp:
        areas = ['numbers', 'scope'] if args.area == 'both' else [args.area]
        for area in areas:
            for name, source in candidates(area):
                root = Path(temp).resolve() / name
                root.mkdir()
                if args.previous and name in ('signed-int', 'parameter'):
                    entry = root / 'main.ku'
                    entry.write_bytes(source)
                    reason = b'JSON value needs runtime storage' if area == 'numbers' else None
                    run(root, args.previous.resolve(strict=True), 'check', entry, expected=1, contains=reason)
                verify(root, stage, ku, args.cc, 'encode-boundary-' + name, source, None)
                print('accepted', name, flush=True)
            for name, source in invalid(area):
                root = Path(temp).resolve() / name
                root.mkdir()
                verify_reject(root, stage, ku, args.cc, source, None, None)
                print('rejected', name, flush=True)


if __name__ == '__main__':
    main()
