"""Bounded Task map regressions, shared native/Runner harness from DEV-06."""

import argparse
from pathlib import Path
import runpy
import subprocess
import tempfile


def main(body, decl=''):
    return decl + '\nasync fn main():null! { ' + body + ' return ok(null) }\n'


CASES = {
    'unicode': (main('s=["  清洗　"," 🙂 "] t=s.map(fn(x:str):str {return x.trim()}) '
                     'println(t.join("|")) println(s[0])'), '清洗|🙂\n  清洗　'),
    'owned': (main('s="甲,乙".split(",") t=s.map(fn(x:str):str {return x}) '
                   'println(t.join("/")) println(s.join("."))'), '甲/乙\n甲.乙'),
    'capture': (main('p="前" s=["a","b"] t=s.map(fn(x:str):str {return p+x}) '
                     'println(t.join("|")) println(p)'), '前a|前b\n前'),
    'updates': (main('n=2 a=[1,2,3] t=a.map(fn(x:int):int {n=n+x return n}) '
                     'println(t[0]) println(t[1]) println(n)'), '3\n5\n8'),
    'lexical': (main('prefix="前" f=fn(x:str):str {return prefix+x.trim()} '
                     's=[" 甲 "," 乙 "] t=s.map(f) println(t.join("|")) println(prefix)'), '前甲|前乙\n前'),
    'borrowed': (main('s=["ab","世界🙂"] t=s.map(Size) println(t[1]) println(s[1])',
                      'fn Size(&x:str):int {return x.len()}'), '3\n世界🙂'),
    'named': (main('s=[" a "," b "] t=s.map(Clean) println(t.join("|")) println(s[0])',
                   'fn Clean(x:str):str {return x.trim()}'), 'a|b\n a '),
    'chain': (main('s=[12,3] t=s.map(fn(x:int):str {return str(x)})'
                   '.map(fn(x:str):int {return x.len()}) println(t[0]) println(t[1])'), '2\n1'),
    'empty': (main('s:[str]=[] t=s.map(fn(x:str):str {return x.trim()}) println(t.len())'), '0'),
    'nested': (main('s=[[1,2],[3]] t=s.map(fn(x:[int]):int {return x.len()}) '
                    'println(t[0]) println(t[1]) println(s.len())'), '2\n1\n2'),
    'nested_strings': (main('s=["甲.乙","丙"] t=s.map(fn(x:str):[str] {return x.split(".")}) '
                            'v=t.map(fn(r:[str]):str {return r.join(":")}) '
                            'println(v.join("/")) println(t.len())'), '甲:乙/丙\n2'),
    'task': (main('s=(await Clean([" a "," b "]))? println(s.join("/"))',
                  'async fn Clean(xs:[str]):[str]! { '
                  'return ok(xs.map(fn(x:str):str {return x.trim()})) }'), 'a/b'),
    'float': (main('s=[1.25,2.5] t=s.map(fn(x:float):float {return x*2.0}) '
                   'println(t[0]) println(t.try_get(1)?)'), '2.5\n5'),
    'float_named': (main('s=[1.25,2.5] t=s.map(Double) println(t[1])',
                         'fn Double(x:float):float {return x*2.0}'), '5'),
    'float_task': (main('s=(await Double([0.25,1.5]))? println(s[0]) println(s[1])',
                        'async fn Double(xs:[float]):[float]! { '
                        'return ok(xs.map(fn(x:float):float {return x*2.0})) }'), '0.5\n3'),
    'float_rows': (main('s=(await Rows([[0.25],[1.5,2.0]]))? '
                        't=s.map(fn(row:[float]):int {return row.len()}) '
                        'println(t[0]) println(t[1])',
                        'async fn Rows(xs:[[float]]):[[float]]! {return ok(xs)}'), '1\n2'),
    'generic_call': (main('s=["甲","乙"] t=s.map(fn(x:str):str {return Id(x)}) '
                          'println(t.join("|")) println(s[1])',
                          'fn Id<T>(x:T):T {return x}'),'甲|乙\n乙'),
    'optional': (main('s:[int|null]=[2,null] t=s.map(fn(x:int|null):bool {return x==null}) '
                      'println(t[0]) println(t[1])'), 'false\ntrue'),
    'record': (main('s=[Point{n:2},Point{n:3}] t=s.map(fn(x:Point):int {return x.n}) '
                    'println(t[0]) println(t[1]) println(s.len())', 'struct Point {n:int}'), '2\n3\n2'),
    'record_return': (main('s=[" a "," b "] t=s.map(fn(x:str):Word {return Word{word:x.trim()}}) '
                           'v=t.map(fn(x:Word):str {return x.word.clone()}) println(v.join("|"))',
                           'struct Word {word:str}'),'a|b'),
    'errors': (main('s=["2","invalid","3"] '
                    'for n in s.map(fn(x:str):int! {return x.parse_int()}) { '
                    'try {println(n?)} catch(e) {println(e.code)} }'), '2\ninvalid_integer\n3'),
    'propagate': (main('xs=["2","bad","3"] '
                       'for y in xs.map(fn(x:str):int! {return ok(x.parse_int()?+10)}) { '
                       'try {println(y?)} catch(e) {println(e.code)} }'), '12\ninvalid_integer\n13'),
    'dictionary': (main('d={a:1,b:2} s=["a","b"] t=s.map(fn(k:str):int {return d[k]}) '
                        'println(t[0]) println(t[1])'), '1\n2'),
    'timer': (main('s="a|b|c".split("|") t=s.map(fn(x:str):str {return x.upper()}) '
                   'time.sleep(1)? println(t.join("+")) println(s.join("|"))',
                   'import {time} from "std"'), 'A+B+C\na|b|c'),
    'record_timer': (main('s=[" 甲 "," 乙 "] t=s.map(fn(x:str):Word {return Word{word:x.trim()}}) '
                          'time.sleep(1)? v=t.map(fn(x:Word):str {return x.word.clone()}) '
                          'println(v.join("|"))', 'import {time} from "std"\nstruct Word {word:str}'),
                     '甲|乙'),
    'index': ('\nasync fn main():null! { s=[[1,2],[3]] t=s.map(fn(x:[int]):int {return x[0]}) println(t[0]) println(t[1]) return ok(null) }\n', '1\n3'),
    'rowrecord': ('struct Point {x:str}\nasync fn main():null! { s=["a","b"] ys=s.map(fn(x:str):Point{return Point{x:x}}) println(ys[1].x) return ok(null) }\n', 'b'),
    'named_optional': ('\nasync fn main():null! { s:[int|null]=[2,null] t=s.map(fn(x:int|null):int|null {return x}) println(t[0]) println(t[1]) return ok(null) }\n', '2\nnull'),
    'optional_string': ('\nasync fn main():null! { s:[str|null]=["ab",null] t=s.map(fn(x:str|null):bool {return x==null}) println(t[0]) println(t[1]) return ok(null) }\n', 'false\ntrue'),
    'str_null': ('\nasync fn main():null! { s=["a","b"] t=s.map(fn(x:str):str|null {return x}) println(t.len()) return ok(null) }\n', '2'),
    'http_map': ('''import {http} from "std"
fn main():null! {
    app=http.service()
    async fn echo(req:HttpRequest):HttpResponse! {
        fields=req.body.split(",")
        clean=fields.map(fn(x:str):str {return x.trim()})
        return ok(http.text(clean.join("|")))
    }
    app.post("/echo",echo)
    app.listen("127.0.0.1:8080")?
    return ok(null)
}''', None),
}

BAD = {
    'argument': main('s=[1,2] ys=s.map(fn(x:str):int {return x.len()}) println(ys.len())'),
    'result': main('s=["甲"] ys=s.map(fn(x:str):int {return x}) println(ys.len())'),
    'propagation': main('s=["1"] ys=s.map(fn(x:str):int {return x.parse_int()?}) println(ys.len())'),
}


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
        for key, source in BAD.items():
            Path(root, 'main.ku').write_text(source, encoding='utf-8')
            result = subprocess.run([cli, 'check', 'main.ku'], cwd=root, capture_output=True, timeout=15)
            assert result.returncode == 1 and b'main.ku' in result.stderr, (key, result)
    print(sum(results), 'of', len(results), 'positive,', len(BAD), 'expected rejections')
    if not all(results):
        raise SystemExit(1)
