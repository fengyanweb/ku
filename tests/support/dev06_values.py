"""Value, collection and time operations across Task suspension points."""
import argparse
from pathlib import Path
import runpy
import subprocess
import tempfile

def main(s):
    return 'async fn main(): null! { '+s+' return ok(null) }\n'
CASES={
    'push_module':('import {array} from "std"\n'+main('println(array.push([1],2).len())'),'2'),
    'push_both':('import {array} from "std"\n'+main('a=[1,2] b=array.push(a.push(3),4) println(a.len()) println(b[2]) println(b[3])'),'2\n3\n4'),
    'push_bool':(main('a=[true] b=a.push(!a[0]) println(b[1]) println(a.len())'),'false\n1'),
    'push_string':(main('s="中🙂" xs=["aa"] ys=xs.push(s) println(xs.join(",")) println(ys.join("/")) println(s)'),'aa\naa/中🙂\n中🙂'),
    'push_alias':(main('xs=["a","b"] xs=xs.push(xs[0]) println(xs.join("-"))'),'a-b-a'),
    'push_empty':(main('xs:[str]=[] ys=xs.push(" a ".trim()) println(ys.join(":")) println(xs.len())'),'a\n0'),
    'push_nullable':('async fn Take(s:str|null):str! {a=["first"] if(s!=null){b=a.push(s) println(s) return ok(b.join("/"))} return ok("empty")}\n'+main('println((await Take("x"))?) println((await Take(null))?)'),'x\nfirst/x\nempty'),
    'push_suspend':('async fn Read():str! {return ok("z")}\n'+main('xs=["q"] ys=xs.push((await Read())?) println(ys.join("+")) println(xs[0])'),'q+z\nq'),
    'push_fail':(main('xs=[3] try {xs=xs.push("bad".parse_int()?)} catch(e){println("caught")} println(xs.len()) println(xs[0])'),'caught\n1\n3'),
    'push_loop':(main('xs:[int]=[] for i in 7 { if (i==1) continue xs=xs.push(i) if (i==4) break } println(xs.len()) println(xs[2])'),'4\n3'),
}
BAD={
    'push_bad':main('println([1].push(true).len())'),
    'push_wrong_count':main('println([1].push(2,3).len())'),
}

CASES.update({
    'leaf': ('import {time} from "std"\nasync fn main():null! {\n    println(time.days_in_month(2028,2)?)\n    return ok(null)\n}\n', '29'),
    'leap': ('import {time} from "std"\nasync fn main():null! {\n    println(time.is_leap(2028))\n    return ok(null)\n}\n', 'true'),
    'steady': ('import {time} from "std"\nasync fn main():null! {\n    println(time.steady_millis() >= 0)\n    return ok(null)\n}\n', 'true'),
    'dates': ('import {time} from "std"\nasync fn month(): int! {\n    time.sleep(1)?\n    return ok(2)\n}\nasync fn days(year: int, index: int): int! {\n    return time.days_in_month(year, index)\n}\nasync fn main(): null! {\n    start = time.steady_millis()\n    println(time.is_leap(1900))\n    println(time.is_leap(2000))\n    println(time.days_in_month(2024, (await month())?)?)\n    println((await days(1900, 2))?)\n    try { (await days(2024, 13))? }\n    catch (e) {\n        println(e.domain + "/" + e.code)\n        println(e.message)\n    }\n    println(time.days_in_month(2023, 1)?)\n    println(time.steady_millis() >= start)\n    return ok(null)\n}\n', 'false\ntrue\n29\n28\ntime/invalid_date\ninvalid month: 13\n31\ntrue'),
})
CASES.update({
    'json_int': (main('println(json.encode(2)?) println(json.stringify(3)?)'), '2\n3'),
    'json_bool': (main('println(json.encode(false)?) println(json.encode(null)?)'), 'false\nnull'),
    'json_str': (main('line="　甲\\n乙🙂 ".trim() println(json.encode(line)?) println(line)'), '"甲\\n乙🙂"\n甲\n乙🙂'),
    'json_real': (main('println(json.encode(0.5)?)'), '0.5'),
    'default_module': ('import {object} from "std"\n'+main('println(object.get_or({x:1},"x",0))'), '1'),
    'default_sync': ('import {object} from "std"\nfn main() { println(object.get_or({x:1},"x",0)) }', '1'),
    'default_miss': (main('v={x:"a"} text=" 张三 ".trim() got=v.get_or("k",text) println(got) println(v["x"])'),'张三\na'),
    'default_null': (main('v={x:null} println(v.get_or("x",true)) println(v.get_or("k",false))'), 'null\nfalse'),
    'default_hold': ('import {time} from "std"\n'+main('v={x:" hi ".trim()} text=" 用户 ".trim() n=v.get_or("x",text) time.sleep(1)? println(n.as_str()?)'),'hi')
})

def clock(body):
    return 'import {time} from "std"\n'+main(body)

CASES.update({
    'time_task_unix': (clock('println(time.unix(time.from_unix(13)))'), '13'),
    'time_task_millis': (clock('println(time.millis(time.from_millis(13)))'), '13'),
    'time_task_negative': (clock('a=time.from_millis(-1001) b=time.from_millis(-999) println(time.unix(a)) println(time.unix(b)) println(time.compare(a,b))'), '-1\n0\n-1'),
    'time_task_hold': (clock('a=time.from_unix(-17) time.sleep(1)? println(time.millis(a)) println(time.unix(a))'), '-17000\n-17'),
    'time_task_copy': (clock('a=time.from_unix(3) b=a a=time.from_millis(7) time.sleep(1)? println(time.millis(b)) println(time.millis(a))'), '3000\n7'),
    'time_task_argument': ('import {time} from "std"\nasync fn later(): int! { time.sleep(1)? return ok(17) }\n'+main('a=time.from_millis(18) println(time.compare(a,time.from_millis((await later())?)))'), '1'),
    'time_task_epoch': (clock('a=time.instant() println(time.unix(a)>0) println(time.unix()>0) println(time.now()>0) println(time.millis()>0) println(time.elapsed(time.from_unix(0))>0)'), 'true\ntrue\ntrue\ntrue\ntrue'),
    'time_task_limits': (clock('println(time.millis(time.from_millis(-8334601228800000))) println(time.millis(time.from_millis(8210266876799999)))'), '-8334601228800000\n8210266876799999'),
    'time_task_unix_limits': (clock('println(time.millis(time.from_unix(-9223372036854775))) println(time.millis(time.from_unix(9223372036854775)))'), '-9223372036854775000\n9223372036854775000'),
})
BAD.update({
    'time_not_time': clock('println(time.unix(1))'),
    'time_not_seconds': clock('println(time.unix(time.from_unix("12")))'),
    'time_wrong_arity': clock('println(time.millis(time.instant(),1))'),
})

if __name__ == '__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument('ku',type=Path)
    parser.add_argument('--native-only',action='store_true')
    parser.add_argument('--emit-only',action='store_true')
    opts=parser.parse_args()
    cli=opts.ku.resolve(strict=True)
    exercise=runpy.run_path(str(Path(__file__).with_name('dev06_text.py')))['exercise']
    with tempfile.TemporaryDirectory() as root:
        statuses=[exercise(cli,root,n,*case,opts) for n,case in CASES.items()]
        for name,program in BAD.items():
            Path(root,'main.ku').write_text(program)
            rejected=subprocess.run([cli,'check','main.ku'],cwd=root,capture_output=True,timeout=15)
            assert rejected.returncode==1 and b'main.ku' in rejected.stderr,(name,rejected)
    print(sum(statuses),'of',len(statuses),'positive,',len(BAD),'expected rejections')
    if not all(statuses):
        raise SystemExit(1)
