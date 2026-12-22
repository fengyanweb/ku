"""Verify a conditional recovery rejoining the caller and owning projected array stores."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse
import sys

sys.dont_write_bytecode = True
from verify_finally_call import binaries
from verify_int_iteration import emit

GUARD = """fn Request(n:int):null! {
    if (n==2) fail "retry"
    if (n==3) fail "stop"
    return ok(null)
}
fn Attempt(n:int):null! {
    if (n>0) {
        try {
            Request(n)?
            return ok(null)
        } catch (issue) {
            if (issue.message=="stop") fail issue.message
            println(issue.message)
        }
    }
    println("continued")
    return ok(null)
}
fn main():null! {
    Attempt(0)?
    Attempt(1)?
    Attempt(2)?
    try { Attempt(3)? } catch (issue) { println(issue.message) }
    return ok(null)
}
"""
REPLACE = """struct Part { ids:[int], bits:[bool] }
fn main():null! {
    alone=Part{ids:[2],bits:[true]}
    next=Part{ids:[3,4],bits:[false]}
    parts:[Part]=[]
    parts=parts.push(alone)
    parts=parts.push(next)
    before=[9,11,24]
    after=[false,true]
    parts[0].ids=before.clone()
    parts[1].bits=after.clone()
    before[0]=20
    after[0]=true
    println(parts[0].ids[0])
    println(parts[0].ids.len())
    println(parts[1].ids[0])
    println(parts[1].bits[0])
    println(parts[0].bits[0])
    return ok(null)
}
"""


def main():
    p = argparse.ArgumentParser()
    p.add_argument('stage', type=Path)
    p.add_argument('--previous', type=Path, required=True)
    p.add_argument('--ku', type=Path, required=True)
    p.add_argument('--cc', default='clang')
    p.add_argument('--sanitize', action='store_true')
    args = p.parse_args()
    args.stage = args.stage.resolve(strict=True)
    for source, name, reason, stdout in [
        (GUARD, 'Attempt', 'unsupported_linked_catch', b'continued\nretry\ncontinued\nstop\n'),
        (REPLACE, 'main', 'linked_int_array_literal', b'9\n3\n3\nfalse\ntrue\n'),
        (REPLACE.replace("after=[false,true]", "after:[bool]=[false,true]"), 'main', 'linked_member_target', b'9\n3\n3\nfalse\ntrue\n'),
    ]:
        with TemporaryDirectory() as td:
            base = Path(td)
            (base/'modules.txt').write_text('main.ku\n')
            (base/'main.ku').write_text(source)
            emit(base, args.previous.resolve(), name, reason)
            tool = args.stage/'bin/ku-bootstrap'
            emit(base, tool, name)
            binaries(base, args, source, stdout)
            print('PASS', name, 'original rejected, Stage0 and standalone agree')
            if source == REPLACE:
                for rhs, diagnostic in [('parts[1].ids', 'linked_member_target'),
                                        ('after.clone()', 'linked_member_rebind_type')]:
                    (base/'main.ku').write_text(REPLACE.replace('before.clone()', rhs))
                    emit(base, tool, name, diagnostic)


if __name__ == '__main__':
    main()
