"""Explicit outer-array clone requires definitions for nested managed records."""
import argparse
from pathlib import Path
import re
import sys
from tempfile import TemporaryDirectory

SOURCE = '''struct Leaf { ids:[str], name:str }
struct Group { left:[Leaf], right:[Leaf] }
struct Document { groups:[Group] }
fn Snapshot(&documents:[Document]):[Document] { return documents.clone() }
fn Inspect(copy:[Document]):int {
    println(copy[0].groups[0].left[0].ids[1])
    return copy[0].groups[0].right.len()
}
fn main():null! {
    leaves:[Leaf]=[]
    leaves=leaves.push(Leaf{ids:["16","42"],name:"保"+"留"})
    sections:[Group]=[]
    sections=sections.push(Group{left:leaves,right:[]})
    docs:[Document]=[]
    docs=docs.push(Document{groups:sections})
    copy=Snapshot(docs)
    println(Inspect(copy))
    println(Inspect(Snapshot(docs)))
    println(docs[0].groups[0].left[0].name)
    return ok(null)
}
'''


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('stage',type=Path)
    p.add_argument('--ku',required=True,type=Path)
    p.add_argument('--cc',default='clang')
    p.add_argument('--previous',required=True,type=Path)
    p.add_argument('--helpers',type=Path,default=Path(__file__).resolve().parent)
    p.add_argument('--sanitize',action='store_true')
    a = p.parse_args()
    a.stage, a.ku = a.stage.resolve(strict=True), a.ku.resolve(strict=True)
    sys.path.insert(0,str(a.helpers.resolve(strict=True)))
    from verify_int_iteration import emit
    from verify_finally_call import binaries
    from verify_projclone import PROGRAM as FLAT
    new, old = a.stage/'bin/ku-bootstrap', a.previous.resolve(strict=True)
    with TemporaryDirectory(prefix='ku-array-kids-') as tmp:
        f = Path(tmp)
        (f/'modules.txt').write_text('main.ku\n')
        entry = f/'main.ku'
        entry.write_text(FLAT)
        assert emit(f,old,'Snapshot') == emit(f,new,'Snapshot'), 'flat array changed'
        entry.write_text(SOURCE)
        _, before = emit(f,old,'Snapshot')
        _, after = emit(f,new,'Snapshot')
        signature = rb'(ku_linked_element_\d+_clone_element)\('
        missing = set(re.findall(signature,before))-set(re.findall(b'static bool '+signature,before))
        assert missing, 'reproducer must exercise missing child'
        names = re.findall(b'static bool '+signature,after)
        assert len(names)==len(set(names))==3
        assert set(names)==set(re.findall(signature,after))
        for symbol in names:
            assert after.index(symbol)==after.index(b'static bool '+symbol)+len(b'static bool ')
        binaries(f,a,SOURCE,'42\n0\n42\n0\n保留\n'.encode())
        print('unchanged flat clone, child before parent, one definition per layout, independent owners')


if __name__ == '__main__':
    main()
