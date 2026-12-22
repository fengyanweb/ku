"""Read-only sync helper calls must never take a frame-owned string."""
import argparse
from pathlib import Path
import runpy
import subprocess
import tempfile

CASES = {
    "view": ("""fn Both(&a:str, &b:str):int {return a.len()+b.len()}
fn Copy(&a:str):str {return a.clone()}
fn With(&a:str,n:int):int{return a.len()+n}
async fn Child(t:str):str! {
    n=Both(t,t)
    println(With(t,n))
    println(Copy(t))
    return ok(t)
}
async fn main():null! {
    s=(await Child("测试🙂"))?
    println(s)
    return ok(null)
}
""", '9\n测试🙂\n测试🙂'),
    "guard": ("""fn Read(&s:str):int! {return s.parse_int()}
async fn Child(s:str):str! {
    try { println(Read(s)?) } catch (e) { println("invalid") }
    return ok(s)
}
async fn main():null! {
    println((await Child("no"))?)
    println((await Child("42"))?)
    return ok(null)
}
""", 'invalid\nno\n42\n42'),
    "loop": ("""fn Size(&s:str):int { return s.len() }
async fn main():null! {
    s="Ž"+ "🙂"
    z=0
    for i in 6 {z+=Size(s)}
    println(z)
    println(s)
    return ok(null)
}
""", '12\nŽ🙂'),
    "positive": ("""fn main() {
    title="outer"
    prefix="kept"
    f=fn(title:str):int {return title.len()+prefix.len()}
    println(f("inside"))
    transferred=title
    println(transferred)
    println(f("x"))
}
""", '10\nouter\n5'),
}

INVALID = {
    "alias": ("""fn Consume(&a:str,b:str):int {return a.len()+b.len()}
async fn main():null! {s="a"+"b" println(Consume(s,s)) return ok(null)}
""", "E0916"),
    "negative": ("""fn main() {
    title="outer"
    prefix="kept"
    f=fn(title:str):int {return title.len()+prefix.len()}
    println(f("inside"))
    transferred=prefix
    println(transferred)
    println(f("x"))
}
""", "closure captured it"),
}


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("ku", type=Path)
    parser.add_argument("--native-only", action="store_true")
    parser.add_argument("--emit-only", action="store_true")
    opts = parser.parse_args()
    ku = opts.ku.resolve(strict=True)
    exercise = runpy.run_path(str(Path(__file__).with_name("dev06_text.py")))["exercise"]
    with tempfile.TemporaryDirectory() as base:
        for name, (source, expected) in CASES.items():
            assert exercise(ku, base, name, source, expected, opts), name
        for name, (source, reason) in INVALID.items():
            Path(base, "main.ku").write_text(source, encoding="utf-8")
            result = subprocess.run([ku, "check", "main.ku"], cwd=base, timeout=15,
                                    stdin=subprocess.DEVNULL, capture_output=True)
            assert result.returncode == 1 and reason in result.stderr.decode(), (name, result)
            print("REJECT", name)
