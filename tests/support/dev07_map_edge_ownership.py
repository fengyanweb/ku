"""Nested row suspension, managed Result copies, deadlines and failure unwinding."""

from pathlib import Path
import runpy


SOURCE = """async fn main():null! {
    xs=[[" 甲 "," a乙 "],[" 丁 "," z🟢 "]]
    rows=xs.map(fn(r:[str]):[str] {return r.map(fn(x:str):str {return x.trim().upper()})})
    clean=rows.map(fn(r:[str]):str {return r.join("+")})
    println(clean.join("|"))
    ys=clean.map(fn(x:str):str! {return ok(x.lower())})
    for n in ys {println(n?)}
    for n in ys {println(n?)}
    return ok(null)
}
"""
OUTPUT = """甲+A乙|丁+Z🟢
甲+a乙
丁+z🟢
甲+a乙
丁+z🟢
""".encode()


if __name__ == '__main__':
    verify = runpy.run_path(str(Path(__file__).with_name('dev07_map_ownership.py')))['main']
    # Two inner rows (four strings), two row outputs, two joins, two
    # Result values. Cancel at each move into its destination prefix.
    verify(SOURCE, OUTPUT, stores=4, aborts=range(1, 11))
