"""Moving an owned array from a record transfers the header, never its elements."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse
import sys

sys.dont_write_bytecode = True
from verify_finally_call import binaries
from verify_int_iteration import emit

DECL = """struct Row { names:[str], version:int }
struct ResultRow { entries:[str], number:int }
"""
STORE = """fn Convert(row:Row):ResultRow! {
    return ok(ResultRow {entries:row.names,number:row.version})
}
"""
MAIN = """fn main():null! {
    word="多"+"字节"
    row=Row {names:[word,"a"],version:7}
    fresh=Convert(row)?
    println(fresh.entries[0].clone())
    println(fresh.number)
    names:[str]=[]
    other=Convert(Row {names:names,version:8})?
    println(other.entries.len())
    return ok(null)
}
"""
REUSED = """fn Convert(row:Row):ResultRow! {
    result=ResultRow {entries:row.names,number:row.version}
    println(row.names.len())
    return ok(result)
}
"""


def main():
    p=argparse.ArgumentParser()
    p.add_argument("stage",type=Path)
    p.add_argument("--previous",required=True,type=Path)
    p.add_argument("--ku",required=True,type=Path)
    p.add_argument("--cc",default="clang")
    p.add_argument("--sanitize",action="store_true")
    a=p.parse_args()
    a.stage=a.stage.resolve(strict=True)
    tool=a.stage/"bin/ku-bootstrap"
    with TemporaryDirectory() as td:
        base=Path(td)
        (base/"modules.txt").write_text("main.ku\n")
        entry=base/"main.ku"
        entry.write_text(DECL+STORE+MAIN)
        emit(base,a.previous.resolve(),"Convert","linked_view_escape")
        _,c=emit(base,tool,"Convert")
        assert b"(KuGuardStringArray){0}" in c and b"ku_linked_clone_string(" not in c, c
        for src,error in [(REUSED,"linked_moved_member"),
                          (STORE.replace("(row:", "(&row:"),"linked_view_escape")]:
            entry.write_text(DECL+src+MAIN)
            emit(base,tool,"Convert",error)
        binaries(base,a,DECL+STORE+MAIN,"多字节\n7\n0\n".encode())
    print("PASS owned string arrays, empty arrays, moved and borrowed fields")


if __name__=="__main__":
    main()
