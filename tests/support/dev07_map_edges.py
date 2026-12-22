"""Regressions for named results, structural objects and nested Task maps.

Each source is kept verbatim, including callbacks with inferred parameters.
Use the ordinary DEV06 CLI harness for native debug, release, Runner and run.
"""

import argparse
from pathlib import Path
import runpy
import subprocess
import tempfile


CASES = {
    'consume_result_in_loop': ('async fn main():null! { xs=["2","bad"] ys=xs.map(fn(x:str):int! {return x.parse_int()}) for n in ys {println(ys.len()) try {println(n?)} catch(e){println(e.code)}} return ok(null) }\n',
              '2\n2\n2\ninvalid_integer'),
    'consume_result_later': ('async fn main():null! { xs=["2","bad"] ys=xs.map(fn(x:str):int! {return x.parse_int()}) for n in ys {try {println(n?)} catch(e){println(e.code)}} println(ys.len()) return ok(null) }\n',
              '2\ninvalid_integer\n2'),
    'named_result': ('\nasync fn main():null! { xs=["2","bad"] ys=xs.map(fn(x:str):int! {return x.parse_int()}) for n in ys {try {println(n?)} catch(e){println(e.code)}} return ok(null) }\n',
              '2\ninvalid_integer'),
    'named_twice': ('async fn main():null! { xs=["2","bad"] ys=xs.map(fn(x:str):int! {return x.parse_int()}) for n in ys {try {println(n?)} catch(e){println(e.code)}} for n in ys {try {println(n?)} catch(e){println(e.code)}} return ok(null) }\n',
              '2\ninvalid_integer\n2\ninvalid_integer'),
    'nested_capture': ('async fn main():null! { n=0 s=[[1,2],[3]] t=s.map(fn(xs:[int]):[int] {return xs.map(fn(x:int):int {n=n+x return n})}) println(t[0][1]) println(t[1][0]) println(n) return ok(null) }\n',
              '3\n6\n6'),
    'nested_cb': ('\nasync fn main():null! { s=[[1,2],[3]] t=s.map(fn(xs:[int]):[int] {return xs.map(fn(x:int):int {return x+1})}) println(t.len()) return ok(null) }\n',
              '2'),
    'nested_deep': ('async fn main():null! { s=[[[2],[3]],[[1,4]]] t=s.map(fn(ys:[[int]]):[[int]] {return ys.map(fn(xs:[int]):[int] {return xs.map(fn(x:int):int {return x+7})})}) println(t[1][0][1]) println(s[0][0][0]) return ok(null) }\n',
              '11\n2'),
    'nested_empty': ('async fn main():null! { s:[[int]]=[[2],[],[3]] t=s.map(fn(xs:[int]):[int] {return xs.map(fn(x:int):int {return x+7})}) println(t[2][0]) println(t.len()) return ok(null) }\n',
              '10\n3'),
    'nested_source': ('async fn main():null! { s=[[1,2],[3]] t=s.map(fn(xs:[int]):[int] {return xs.map(fn(x:int):int {return x+1})}) println(s.len()) println(t.len()) return ok(null) }\n',
              '2\n2'),
    'nested_str': ('async fn main():null! { s=[["甲"," 乙 "],[" 丙 "]] t=s.map(fn(xs:[str]):[str] {return xs.map(fn(x:str):str {return x.trim()})}) v=t.map(fn(a:[str]):str{return a.join(",")}) println(v.join("|")) return ok(null) }\n',
              '甲,乙|丙'),
    'nested_values': ('async fn main():null! { s=[[1,2],[3]] t=s.map(fn(xs:[int]):[int] {return xs.map(fn(x:int):int {return x+1})}) println(t[0][1]) println(t[1][0]) return ok(null) }\n',
              '3\n4'),
    'obj_lookup': ('async fn main():null! { s=[{u:"甲",v:"乙"},{u:"丙",v:"丁"}] k="v" v=s.map(fn(x){return x[k]}) println(v.join("|")) println(s[0].v) return ok(null) }\n',
              '乙|丁\n乙'),
    'obj_mixed_fields': ('async fn main():null! { s=[{u:1,v:"乙"},{u:3,v:"丁"}] v=s.map(fn(x){return x["v"]}) println(v.join("|")) return ok(null) }\n',
              '乙|丁'),
    'obj_nested': ('async fn main():null! { s=[{data:{n:2}},{data:{n:3}}] t=s.map(fn(x){return x.data.n}) println(t[1]) return ok(null) }\n',
              '3'),
    'obj_reuse': ('async fn main():null! { s=[{u:2},{u:3}] t=s.map(fn(x){return x.u}) println(s.len()) println(s[1].u) println(t[1]) return ok(null) }\n',
              '2\n3\n3'),
    'objdynamic': ('async fn main():null! { s=[{u:2},{u:3}] k="u" t=s.map(fn(x){return x[k]}) println(t[1]) return ok(null) }\n',
              '3'),
    'object': ('\nasync fn main():null! { s=[{u:2},{u:3}] t=s.map(fn(x){return x.u}) println(t[1]) return ok(null) }\n',
              '3'),
    'objfields': ('async fn main():null! { s=[{u:"甲",n:1},{n:2,u:"乙"}] t=s.map(fn(x){return x.u+str(x.n)}) println(t.join("|")) return ok(null) }\n',
              '甲1|乙2'),
    'objoutput': ('async fn main():null! { s=[2,3] t=s.map(fn(x:int){return {n:x}}) v=t.map(fn(y){return y.n}) println(v[1]) return ok(null) }\n',
              '3'),
    'objstr': ('async fn main():null! { s=[{u:"甲"},{u:"乙"}] t=s.map(fn(x){return x.u.clone()}) println(t.join("|")) return ok(null) }\n',
              '甲|乙'),
}

BAD_SHAPE = 'async fn main():null! { s=[{u:2},{v:3}] t=s.map(fn(x){return x.u}) println(t[1]) return ok(null) }\n'
MISSING_KEY = 'async fn main():null! { s=[{u:2},{u:3}] k="v" t=s.map(fn(x){return x[k]}) println(t[1]) return ok(null) }\n'


def check_errors(cli, folder, emit_only):
    source = Path(folder, 'main.ku')

    def invoke(*args):
        return subprocess.run(args, cwd=folder, capture_output=True, timeout=60)

    source.write_text(BAD_SHAPE, encoding='utf-8')
    result = invoke(cli, 'check', source.name)
    assert result.returncode == 1 and b'E0301' in result.stderr, result

    source.write_text(MISSING_KEY, encoding='utf-8')
    if emit_only:
        result = invoke(cli, 'build', '--native', source.name)
        assert result.returncode == 0, result
        return

    error = b"object has no key 'v'"
    result = invoke(cli, 'run', source.name)
    assert result.returncode != 0 and error in result.stderr and not result.stdout, result
    result = invoke(cli, 'build', '--release', '--offline', source.name, '-o', 'app')
    assert result.returncode == 0 and b'native c ok:' in result.stdout + result.stderr, result
    result = invoke(Path(folder, 'app'))
    assert result.returncode != 0 and error in result.stderr and not result.stdout, result


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('ku', type=Path)
    parser.add_argument('--native-only', action='store_true')
    parser.add_argument('--emit-only', action='store_true')
    parser.add_argument('--cases', nargs='+', choices=CASES)
    args = parser.parse_args()
    cli = args.ku.resolve(strict=True)
    exercise = runpy.run_path(str(Path(__file__).with_name('dev06_text.py')))['exercise']
    with tempfile.TemporaryDirectory() as root:
        results = [exercise(cli, root, key, *CASES[key], args) for key in args.cases or CASES]
        check_errors(cli, root, args.emit_only)
    print(sum(results), 'of', len(results), 'positive, 1 checker rejection, 1 missing key')
    if not all(results):
        raise SystemExit(1)
