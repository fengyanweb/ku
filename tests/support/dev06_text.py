"""Compare the same programs through the ordinary CLI, C and explicit Runner.

Use --baseline only to record the pre-change result, never for acceptance.
--emit-only checks the original emit gate without starting any servers.
"""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile

CASES = {
    'module': ('import {string} from "std"\nasync fn main():null! { println(string.trim("　张三 🙂 ")) return ok(null) }', '张三 🙂'),
    'borrow': ('async fn main():null! { s="  学 Ku　" println(s.trim()) println(s) return ok(null) }', '学 Ku\n  学 Ku　'),
    'case': ('async fn main():null! { println("ΟΔΟΣ".lower()) println("straße".upper()) return ok(null) }', 'οδος\nSTRASSE'),
    'helper': ('fn Clean(s:str):str {return s.trim()} async fn main():null! {println(Clean("  ab ")) return ok(null)}','ab'),
    'split_join': ('async fn main():null! { s="::a::::中::" parts=s.split("::") println(parts.join("/")) println(parts.len()) return ok(null) }','/a//中/\n5'),
    'empty': ('async fn main():null! { println("".split("").join("|")) println("🙂书".split("").join(":")) println("".lines().len()) return ok(null) }','|\n:🙂:书:\n0'),
    'chars': ('async fn main():null! {println("🙂é".chars().join("|")) return ok(null)}','🙂|e|́'),
    'lines': (r'async fn main():null! { println("甲\r\n\n乙\n".lines().join("::")) return ok(null) }','甲::::乙'),
    'int_result': ('async fn Convert(s:str):int! {return s.trim().parse_int()} async fn main():null! { println((await Convert(" -9223372036854775808 "))?) return ok(null) }','-9223372036854775808'),
    'float_result': ('async fn Convert(s:str):float! {return s.parse_float()} async fn main():null! { println((await Convert("2.5e-1"))?) return ok(null) }','0.25'),
    'utf8_search': ('async fn main():null! {s="中🙂abababa" println(s.index_of("ababa")) println(s.index_of("xxx")) println(s.index_of("")) println(s.ends_with("aba")) println(s.starts_with("中")) return ok(null)}','2\n-1\n0\ntrue\ntrue'),
    'module_array': ('import {string,array} from "std"\nasync fn main():null! {println(array.join(string.split("中&英","&")," / ")) return ok(null)}','中 / 英'),
    'transfer': ('async fn Read(s:str):[str]! {return ok(s.split(","))} async fn main():null! {a=(await Read("一,二"))? b=(await Read("三,四"))? println(a.join("/")) println(b.join("+")) return ok(null)}','一/二\n三+四'),
    'recovery': ('async fn main():null! { try { "xx".parse_int()? } catch(e) { println(e.domain + "/" + e.code) } println(" 9 ".trim().parse_int()?) return ok(null) }','string/invalid_integer\n9'),
    'loop': ('async fn main():null! {i=0 while (i<5) {i+=1 s=" ab ".trim() if(i==2) continue if(i==4) break println(s)} return ok(null)}','ab\nab'),
    'json': (r'fn main():null! {try {json.decode("[\"中\",x]")?} catch(e) {println(e.domain+"/"+e.code) println(e.message)} return ok(null)}','json/parse_error\nexpected json value at byte 7'),
    'async_json': (r'async fn main():null! {try {json.decode("[\"中\",x]")?} catch(e) {println(e.domain+"/"+e.code) println(e.message)} return ok(null)}','json/parse_error\nexpected json value at byte 7'),
    'nullable': ('async fn Clean(s:str|null):str! { if (s!=null) return ok(s.trim()) return ok("none") } async fn main():null! {println((await Clean("  abc "))?) println((await Clean(null))?) return ok(null)}','abc\nnone'),
    'json_details': ('fn main():null! { try {json.decode("trux")?} catch(e) {println(e.domain+"/"+e.code+" "+e.message)} try {json.decode("[\\"中\\",fal]")?} catch(e) {println(e.domain+"/"+e.code+" "+e.message)} try {json.decode("{x:3}")?} catch(e) {println(e.domain+"/"+e.code+" "+e.message)} try {json.decode("9223372036854775808")?} catch(e) {println(e.domain+"/"+e.code+" "+e.message)} try {json.decode("\\"\\\\uD800\\"")?} catch(e) {println(e.domain+"/"+e.code+" "+e.message)} return ok(null)}', 'json/parse_error invalid json literal at byte 0\njson/parse_error invalid json literal at byte 7\njson/parse_error expected json string at byte 1\njson/parse_error invalid json number at byte 19\njson/parse_error high surrogate must be followed by a low surrogate at byte 7'),
    'module_forms': ('import {string} from "std"\nasync fn main():null! {s="书a" println(string.len(s)) println(string.byte_len(s)) println(string.contains(s,"a")) return ok(null)}', '2\n4\ntrue'),
    'replace': ('import {string} from "std"\nasync fn main():null! {println("aaa中aa".replace("aa","X")) println(string.replace("k🙂","","-")) println("a".replace("a","").len()) return ok(null)}', 'Xa中X\n-k-🙂-\n0'),
    'slice': ('async fn main():null! {s="甲乙🌟丁" println(s.slice(1,3)?) try {s.slice(4,9)?} catch(e) {println(e.code) println(e.message)} println((s.slice(0,0)?).len()) return ok(null)}', '乙🌟\nslice_error\nstring.slice end 9 out of bounds for length 4\n0'),
    'compose': ('async fn main():null! { s="  Hello 世界  " println(s.trim().replace("世","中").slice(6,8)?) return ok(null)}', '中界'),
    'compound': ('async fn main():null! {a="你好" a+=" 世界 ".trim() n=3 n*=2 println(a) println(n) return ok(null)}', '你好世界\n6'),
    'empty_array': ('async fn main():null! {println("".lines().is_empty()) return ok(null)}', 'true'),
    'case_recover': ('async fn main():null! {try { " 0x2 ".trim().parse_float()? } catch(e) {println(e.code)} println(" 0.5 ".trim().parse_float()?) return ok(null)}', 'invalid_float\n0.5'),
    'math': ('import {math} from "std"\nasync fn main():null! {println(math.sqrt(4.0)==2.0) println(math.hypot(3.0,4.0)==5.0) println(math.is_finite(math.pi())) println(math.is_nan(math.sqrt(-1.0))) return ok(null)}', 'true\ntrue\ntrue\ntrue'),
    'array_forms': ('import {array} from "std"\nasync fn main():null! {x=[1,2] println(array.len(x)) println(array.is_empty(x)) return ok(null)}', '2\nfalse'),
    'generic': ('fn Text<T>(x:T):T {return x} async fn main():null! { println(Text(" wow ").trim()) return ok(null) }', 'wow'),
    'map': ('async fn main():null! { xs=[1,2,3] println(xs.map(fn(x:int):int {return x+1}).len()) return ok(null)}', '3'),
    'map_chain': ('async fn main():null! {k=2 xs=[1,2,3] ys=xs.map(fn(x:int):int {return x*k}).map(fn(v:int):bool {return v>3}) println(ys.try_get(1)?) println(xs.try_get(1)?) return ok(null)}', 'true\n2'),
    'map_named': ('fn Double(n:int):int {return 2*n} async fn main():null! {xs=[2,4] ys=xs.map(Double) println(ys.try_get(0)?) return ok(null)}', '4'),
    'map_empty': ('async fn main():null! {xs:[int]=[] ys=xs.map(fn(n:int):int {return n+2}) println(ys.len()) return ok(null)}', '0'),
    'map_lexical': ('async fn main():null! {m=fn(v:int):bool {return v>1} xs=[1,2] ys=xs.map(m) println(ys.try_get(1)?) return ok(null)}', 'true'),
    'limits': ('async fn main():null! {s=[[[[1,2]]]] println(s.len()) return ok(null)}', '1'),
}
CASES['steps'] = ('async fn main():null! {s="' + '　'*1400 + '可用' + ' '*1300 + '" println(s.trim()) println("  ".trim().len()) println("".trim().len()) return ok(null)}','可用\n0\n0')
HTTP = '''import {http, string} from "std"
fn main(): null! {
    app = http.service()
    async fn echo(req: HttpRequest): HttpResponse! {
        return ok(http.text(string.trim(req.body.clone())))
    }
    app.post("/echo", echo)
    app.listen("127.0.0.1:8080")?
    return ok(null)
}
'''

def check(ku, args, folder, expected=None):
    r = subprocess.run([str(ku), *args], cwd=folder, capture_output=True,
                       timeout=65, stdin=subprocess.DEVNULL)
    out=r.stdout.decode().replace('\r\n','\n')
    if r.returncode or r.stderr or (expected is not None and out!=expected+'\n'):
        raise ValueError((args,r.returncode,r.stderr[:500],out[:400],expected))
    return out

def exercise(ku,root,name,source,expected,options):
    phase='check'
    try:
        with tempfile.TemporaryDirectory(dir=root,prefix='ku 组合 ') as folder:
            d=Path(folder)
            (d/'main.ku').write_text(source,encoding='utf-8')
            check(ku,['check','main.ku'],d)
            if options.emit_only or name.startswith('http'):
                phase='emit'
                check(ku,['build','--native','main.ku'],d)
            else:
                for backend,flags in [('native',[]),('release',['--release']),('runner',['--backend','runner','--release'])]:
                    if options.native_only and backend!='release':continue
                    phase=backend+'-build'
                    report=check(ku,['build','--offline','main.ku',*flags,'-o','app'],d)
                    if backend!='runner' and 'native c ok:' not in report:
                        raise ValueError('no native receipt')
                    phase=backend+'-execute'
                    check(d/'app',[],d,expected)
                phase='run'
                check(ku,['run','main.ku'],d,expected)
    except (ValueError,subprocess.TimeoutExpired) as exc:
        print('FAIL',name,phase,str(exc)[:520],flush=True)
        return False
    print('PASS',name,flush=True)
    return True

if __name__=='__main__':
    p=argparse.ArgumentParser()
    p.add_argument('ku',type=Path)
    p.add_argument('--baseline',action='store_true')
    p.add_argument('--emit-only',action='store_true')
    p.add_argument('--native-only',action='store_true')
    p.add_argument('--cases',nargs='+')
    opt=p.parse_args()
    cli=opt.ku.resolve(strict=True)
    print(cli,hashlib.sha256(cli.read_bytes()).hexdigest(),flush=True)
    cases=dict(CASES,http=(HTTP,None),http_method=(HTTP.replace(', string','').replace('string.trim(req.body.clone())','req.body.trim()'),None))
    with tempfile.TemporaryDirectory() as root:
        passed=[exercise(cli,root,n,*cases[n],opt) for n in opt.cases or cases.keys()]
    print('passed',sum(passed),'of',len(passed),flush=True)
    if not opt.baseline and not all(passed):raise SystemExit(1)
