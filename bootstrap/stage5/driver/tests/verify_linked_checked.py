"""Checked int lookups on live linked dictionaries. Run beside verify_linked_dict.py."""
import argparse
from pathlib import Path
import tempfile

from verify_linked_dict import check, main


# Separate providers exercise a live array view, first-visit insertion,
# stable lookups after writes, and both checked predicate operators.
VISIT = '''fn Visit(items: [str]): null! {
    ids = {}
    for word in items {
        slot = ids.get_or(word, 0).as_int()?
        if (slot == 0) {
            ids[word] = items.len()
            println(word)
        }
        if (ids.get_or(word, 0).as_int()? == 0) fail "missing entry"
        if (ids.get_or(word, 0).as_int()? != 3) fail "wrong count"
        println(slot)
    }
    return ok(null)
}
'''

ENTRY = 'import {Visit} from "./lib.ku"\n' + main('Visit(["a","b","a"])?')
CASES = {
    'first-visit': (ENTRY, VISIT, b'a\n0\nb\n0\n3\n'),
    'checked-fallback': (main('m={} k="键" missing=8 old=m.get_or(k,missing).as_int()? '
                               'm[k]=4 now=m.get_or(k,missing).as_int()? '
                               'm[k]=7 println(old) println(now) '
                               'if(m.get_or(k,0).as_int()?!=now){println(k)}'),
                         None, '8\n4\n键\n'.encode()),
    'string-length': (main('m={} key="字幕" m[key]=key.len() '
                           'n=m.get_or(key,0).as_int()? println(n) println(key)'),
                      None, '2\n字幕\n'.encode()),
    'int-array-length': (main('m={} a=[4,5] m["n"]=a.len() '
                              'n=m.get_or("n",0).as_int()? println(n) println(a.len())'),
                         None, b'2\n2\n'),
    'two-tables': (main('a={} b={} a["x"]=1 b["x"]=2 '
                        'left=a.get_or("x",0).as_int()? right=b.get_or("x",0).as_int()? '
                        'if(a.get_or("x",0)==left){println(right)} '
                        'if(b.get_or("x",0).as_int()?!=left){println(left)}'),
                   None, b'2\n1\n'),
    'guarded-failure': (main('m={} m["key"]=5 '
                             'try { slot=m.get_or("key",0).as_int()? '
                             'if(slot==5){fail "inside"} println("unexpected") } '
                             'catch (err) { println(err.message) } '
                             'if(m.get_or("key",0).as_int()?==5){println("live")}'),
                        None, b'inside\nlive\n'),
}

# All of these must be rejected by both the reference and the Ku compiler.
NEGATIVE = {
    'plain-function': ('fn Read():int { m={} m["k"]=1 n=m.get_or("k",0).as_int()? return n }\n'
                       + main('println(Read())')),
    'moved-key': main('m={} m["k"]=1 key="k" saved=key n=m.get_or(key,0).as_int()? println(n) println(saved)'),
    'invalid-cast-arity': main('m={} m["x"]=1 n=m.get_or("x",0).as_int(42)? println(n)'),
    'invalid-receiver': main('m={} i=3 m["x"]=i.len() n=m.get_or("x",0).as_int()? println(n)'),
    'moved-length': main('m={} a=[1,2] saved=a m["x"]=a.len() n=m.get_or("x",0).as_int()? println(n) println(saved.len())'),
    'checked-constant': main('M={} M["x"]=4 if(M.get_or("x",0).as_int()?==4){println(1)}'),
    'invalid-key': main('m={} m["x"]=4 if(m.get_or(7,0).as_int()?==4){println(1)}'),
}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', type=Path, required=True)
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    for name, inputs in [*CASES.items(), *((key, (src, None, None)) for key, src in NEGATIVE.items())]:
        with tempfile.TemporaryDirectory() as tmp:
            check(Path(tmp).resolve(), args.stage.resolve() / 'bin/ku-stage5', args.ku.resolve(),
                  args.cc, name, *inputs)
        print('passed', name, flush=True)
