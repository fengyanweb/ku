"""Differential checks for checked comparisons and multi-level JSON projections."""
import argparse
from pathlib import Path
import tempfile

from verify_linked_json import MAIN, run, verify


READER = '''fn Get(&value:str):str! {
    return ok(value.clone())
}
fn Read(&text:str):str! {
    doc = json.decode(text)?
    key = "header"
    field = "name"
    if (Get("雪")? != doc[key]?["meta"]?[field]?.as_str()?) {
        fail "unexpected name"
    }
    if (doc[key]?["status"]?.as_int()? == doc["result"]?["id"]?.as_int()?) {
        return doc["result"]?["message"]?.as_str()
    }
    return ok("mismatch")
}
'''
CASES = [
    (r'{"header":{"meta":{"name":"雪"},"status":7},"result":{"id":7,"message":"a\u0000b"}}',
     0, b'a\0b\n', b''),
    (r'{"header":{"meta":{"name":"\u96ea"},"status":-1},"result":{"id":0}}',
     0, b'mismatch\n', b''),
    (r'{"header":{"meta":{"name":"x"}}}', 1, b'', b'unexpected name\n'),
    (r'{}', 1, b'', b'missing object key: header\n'),
    (r'{"header":{}}', 1, b'', b'missing object key: meta\n'),
    (r'{"header":{"meta":{}}}', 1, b'', b'missing object key: name\n'),
    (r'{"header":null}', 1, b'', b'expected object value\n'),
    (r'{"header":{"meta":{"name":1}}}', 1, b'', b'expected str value\n'),
    (r'{"header":{"meta":{"name":"雪"},"status":"7"}}', 1, b'', b'expected int value\n'),
    (r'{"header":{"meta":{"name":"雪"},"status":2},"result":{}}', 1, b'', b'missing object key: id\n'),
    (r'{"header":{"meta":{"name":"雪"},"status":2},"result":{"id":2}}',
     1, b'', b'missing object key: message\n'),
]
CAUGHT_READER = '''fn Read(&text:str):str! {
    item = json.parse(text)?
    try {
        if (item["left"]?["label"]?.as_str()? == item["right"]?["label"]?.as_str()?) {
            return ok("equal")
        }
    } catch (error) { return ok(error.code.clone()) }
    return ok("different")
}
'''
CAUGHT_CASES = [
    ('{"left":{"label":"a"},"right":{"label":"a"}}', 0, b'equal\n', b''),
    ('{"left":{"label":"a"},"right":{"label":"b"}}', 0, b'different\n', b''),
    ('{"left":{"label":"a"}}', 0, b'missing_key\n', b''),
    ('{"left":{"label":3}}', 0, b'type_mismatch\n', b''),
    ('{"left":{"label":"a"},"right":false}', 0, b'type_unsupported\n', b''),
]


def rejected(root, opts):
    source = root / 'main.ku'
    source.write_text(MAIN, encoding='utf-8')
    for key, body in {
        'moved': 'moved = doc return doc["a"]?["b"]?.as_str()',
        'result': 'return doc["a"]?["b"]?.as_int()',
        'key': 'return doc[false]?["b"]?.as_str()',
    }.items():
        (root / 'read.ku').write_text(
            'fn Read(&text:str):str! { doc=json.parse(text)? ' + body + ' }\n', encoding='utf-8')
        run(root, opts.ku, 'check', source, reject=True)
        stage = opts.stage / 'bin/ku-stage5'
        run(root, stage, 'check', source, reject=True)
        run(root, stage, 'build', source, '-o', root / key, reject=True)
        if (root / key).exists():
            raise AssertionError(key)
        print('rejected', key, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    args.stage = args.stage.resolve()
    args.ku = args.ku.resolve()
    for library, cases in [(READER, CASES), (CAUGHT_READER, CAUGHT_CASES)]:
        with tempfile.TemporaryDirectory() as tmp:
            verify(Path(tmp).resolve(), args, library, cases)
    with tempfile.TemporaryDirectory() as tmp:
        rejected(Path(tmp).resolve(), args)
