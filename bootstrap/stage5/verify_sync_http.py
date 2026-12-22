#!/usr/bin/env python3
"""Compose and exercise Ku synchronous service lowering. Never starts a listener."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
HELPERS = ('numeric.ku', 'products_read.ku', 'common.ku', 'host.ku', 'host.h', 'host.c', 'sha256.c', 'ku.interop')

from copy_http import EXPECTED


def require(ok, message):
    if not ok:
        raise AssertionError(message)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def invoke(root, *argv, timeout=60):
    proc = subprocess.run(argv, cwd=root, stdin=subprocess.DEVNULL, capture_output=True, timeout=timeout)
    require(proc.returncode == 0, (argv, proc.returncode, proc.stdout[:128], proc.stderr[:512]))
    return proc.stdout


def declared(root, flow, source):
    (root / 'module.ku').write_bytes(source)
    (root / 'mode').write_bytes(b'declared')
    raw = invoke(root, flow)
    require((root / 'module.ku').read_bytes() == source, 'source changed by reader')
    ops = [json.loads(x) for x in raw.splitlines()]
    require(ops and ops[-1]['kind'] == 'Program' and len(ops) <= 2048, 'unexpected ProductTree input')
    for i, op in enumerate(ops, 1):
        require(op['id'] == i, 'unstable operation numbering')
        for edges in [op['args'], *op['regions']]:
            require(all(type(n) is int and 0 < n < i for n in edges), ('invalid operand', i))
    (root / 'declared.ir').write_bytes(raw)
    return ops


APP = 'examples/http_server.ku'
STANDALONE = r'''import { http } from "std"
fn Echo(&r:HttpRequest):HttpResponse { return http.text(201,r.body.clone()) }
fn main():null! {
    router=http.server()
    router.post("/view",Echo)
    router.get("/again",Echo)
    router.get("/html",fn() { return http.html(202,"雪.\"\\") })
    router.post("/none",fn(r:HttpRequest) { return http.empty(205) })
    println("一 \"hello\" \\")
    return router.listen("invalid")
}
'''
BASIC = '''import { http } from "std"
fn a() { return http.text("ok") }
fn main():null! {
    app=http.service()
    app.get("/",a)
    app.listen("invalid")?
    return ok(null)
}
'''
INVALID = [
    ('entry_type', ':null!', ':int!', 'expected null result'),
    ('direct_return', ':null!', ':null', 'expected result'),
    ('no_handler', '("/",a)', '("/",unknown)', 'missing handler'),
    ('type', '("/",a)', '("/",fn(r:str){return http.empty()})', 'incompatible request'),
    ('borrow', '("/",a)', '("/",fn(r){return http.text(r.body)})', 'requires owned body'),
    ('no_init', 'http.service()', 'http.service(1)', 'default options'),
    ('inactive', 'fn main', 'fn unchecked() { return unknown(1) }\nfn main', 'unchecked function'),
    ('no_route', 'app.get("/",a)', 'println("hello")', 'expected registered route'),
    ('logging', 'app.get("/",a)', 'println("before")\n    app.get("/",a)', 'expected contiguous routes'),
    ('different_server', 'app.listen', 'other.listen', 'wrong listener'),
    ('ignored_error', '("invalid")?', '("invalid")', 'must propagate'),
    ('dynamic', '("invalid")?', '(address)?', 'expected literal address'),
    ('wrong_return', 'ok(null)', 'ok(1)', 'expected ok(null)'),
    ('extra_effect', 'app.listen', 'log("oops")\n    app.listen', 'expected method'),
    ('escaped', 'app.listen', 'x=app\n    app.listen', 'unhandled statement'),
    ('wrong_route_receiver', 'app.get', 'other.get', 'wrong receiver'),
    ('extra_import', 'http }', 'http, time }', 'missing or unused time'),
    ('bad_print', 'app.listen', 'println(10)\n    app.listen', 'dynamic startup text'),
]
STRICT = ('-std=c11','-O2','-pthread','-Wall','-Wextra','-Werror','-pedantic-errors')


def probe_tools(root, args, modules):
    project = root / 'probe-src'
    src = project / 'src'
    src.mkdir(parents=True)
    files = {args.driver/name:project/name for name in ('ku.mod','ku.lock')}
    files.update({args.driver/'src'/name:src/name for name in HELPERS})
    (src/"main.ku").write_text('import {ProductTree} from "./products_read.ku"\nimport {HttpProgram} from "./http_main.ku"\n\nfn main():null! {\n    ops=ProductTree("declared.ir",true,true)?\n    print(HttpProgram(ops)?)\n    return ok(null)\n}\n')
    for path,target in files.items():
        require(path.is_file() and not path.is_symlink(), path)
        shutil.copyfile(path, target)
    for name,code in modules.items():
        (src/(name+'.ku')).write_text(code)
    tools = []
    if args.ku:
        tool = root/'reference'
        invoke(project,args.ku.resolve(),'i','--locked')
        invoke(project,args.ku.resolve(),'build','--offline','--release','src/main.ku','-o',tool,timeout=180)
        tools.append(tool)
    if args.self_build:
        tool = root/'self'
        invoke(project,args.compiler,'check','src/main.ku','--root','.')
        invoke(project,args.compiler,'build','src/main.ku','--root','.','--cc',args.cc,'-o',tool,timeout=240)
        tools.append(tool)
    require(all(sha(a)==sha(b) for a,b in files.items()), 'existing source or dependency changed')
    require(tools,'expected a Stage 0 oracle')
    print('HTTP probe SHA256', {str(t):sha(t) for t in tools},flush=True)
    return tools


def sites_and_output(ops, output, expected):
    main, = [ops[i-1] for i in ops[-1]['args'] if ops[i-1]['kind']=='Function' and ops[i-1]['text']=='main']
    sites,strings = [],[]
    for stmt_id in main['regions'][0]:
        stmt=ops[stmt_id-1]
        if stmt['kind']!='ExprStmt': continue
        call=ops[stmt['args'][0]-1]
        if call['kind']!='Call': continue
        if len(call['args'])==3:
            sites.append(stmt_id)
        elif ops[call['args'][0]-1]['text']=='println':
            strings.append(ops[call['args'][1]-1]['text'])
    require(len(sites)==expected,('wrong registrations',sites,expected))
    require(output.startswith(b'#include "ku_stage_http.h"\n'), 'header binding')
    require(output.endswith(b'int main(void) { return (int)ku_stage_service_entry(); }\n'),'process status')
    for pattern in (rb'    ku_register_leaf_([0-9]+)\(app\);',rb'static void ku_register_leaf_([0-9]+)\(KuHttpServer\* app\)'):
        found=[int(x)+1 for x in re.findall(pattern,output)]
        require(found==sites,('out of order or missing',found,sites))
    body=output.split(b'static KuResult_null ku_main(void) {',1)[1]
    startup=body[body.index(b'ku_http_server_new()'):body.index(b'ku_http_listen(app,')]
    require(startup.count(b'ku_string_write(stdout,')==len(strings),'startup messages')
    for string in strings:
        literal=('{'+''.join(str(n)+',' for n in string.encode())+'0};').encode()
        require(literal in startup,('corrupt startup bytes',literal))
        startup=startup.split(literal,1)[1]
    for needle in (b'ku_http_server_new()',b'ku_http_listen(app,',b'__ku_sync_take()',b'ku_service_output_exit(0)'):
        require(body.count(needle)==1,('handoff',needle))
    require(body.count(b'ku_result_drop_null(&result);')==3 and b'ku_http_server_free(' not in output,'ownership')
    return sites


def verify_install(root, args, source, generated, sites):
    compiler=args.compiler
    name='source.ku'
    (root/name).write_bytes(source)
    opts=[name,'--root','.']
    invoke(root,compiler,'check',*opts)
    ir=json.loads(invoke(root,compiler,'ir',*opts))
    require(ir['http_route_statements']==sites, ('route IR',sites,ir.get('http_route_statements')))
    out=root/'bundle'
    invoke(root,compiler,'emit-c',*opts,'-o',out)
    provider=out/'provider-0000'
    require((provider/'emitted.c').read_bytes()+(provider/'caller.c').read_bytes()==generated,'integrated code drift')
    header=out/'include/ku_stage_http.h'
    require(header.is_file() and not header.is_symlink(), 'not self-contained')
    if args.header:
        require(sha(header)==sha(args.header),'runtime drift')
    invoke(root,compiler,'build',*opts,'--cc',args.cc,'-o',root/'service',timeout=180)
    require((root/'service').is_file() and (root/name).read_bytes()==source,'installation round trip')


def check_cases(root, args, tools):
    flow=args.stage.resolve()/'bin/ku-flow'
    positive=[('listening',BASIC.encode(),1),('renamed',STANDALONE.encode(),4)]
    if args.fixtures:
        original=args.fixtures/APP
        require(sha(original)=='1069a40f07fea8a7cb7a13811e873d860d3e5b9261cbc53caf51994e273cbd6b', 'fixture drift')
        positive.append(('actual',original.read_bytes(),8))
    for label,source,expected in positive:
        work=root/label
        work.mkdir()
        ops=declared(work,flow,source)
        codes=[invoke(work,t) for t in tools]
        code=codes[0]
        require(all(c==code for c in codes), 'Stage0/Stage1 drift')
        sites=sites_and_output(ops,code,expected)
        if args.header:
            inc=work/'runtime'
            inc.mkdir()
            shutil.copyfile(args.header,inc/'ku_stage_http.h')
            (work/'service.c').write_bytes(code)
            invoke(work,args.cc,*STRICT,'-isystem',inc,'service.c','-lm','-o','service-probe',timeout=180)
        if args.integrated:
            app=work/'app'
            app.mkdir()
            verify_install(app,args,source,code,sites)
        print(label,'route statement IDs',sites,flush=True)
    for label,needle,replacement,msg in INVALID:
        work=root/label
        work.mkdir()
        require(BASIC.count(needle)==1,('negative case anchor',label))
        source=BASIC.replace(needle,replacement).encode()
        declared(work,flow,source)
        for tool in tools:
            p=subprocess.run([tool],cwd=work,capture_output=True,stdin=subprocess.DEVNULL,timeout=60)
            require(p.returncode==1 and not p.stdout and msg.encode() in p.stderr,
                    (label,str(tool),msg,p.returncode,p.stdout[:80],p.stderr[:400]))
        if args.integrated:
            proc=subprocess.run([args.compiler,'check','module.ku','--root','.'],cwd=work,
                                capture_output=True,stdin=subprocess.DEVNULL,timeout=90)
            require(proc.returncode!=0 and bool(proc.stderr),('unchecked negative',label))
    print('passed',len(positive),'positive,',len(INVALID),'negative cases. No listeners started.',flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    parser.add_argument("--fixtures", type=Path, required=True)
    parser.add_argument("--ku", type=Path, required=True, help="explicit Stage 0 oracle")
    parser.add_argument("--driver", type=Path, default=HERE/"driver")
    parser.add_argument("--self-build", action="store_true", help="also compile the standalone probe with Stage5")
    parser.add_argument("--cc", default="clang")
    args = parser.parse_args()
    args.integrated = True
    args.compiler = args.stage.resolve()/"bin/ku-stage5"
    args.header = args.stage/"bootstrap/stage5/runtime/ku_stage_http.h"
    require(sha(args.header) == EXPECTED, "runtime drift")
    names = ("http_response", "http_json", "http_json_sources", "http_service", "http_main")
    modules = {name: (args.driver/"src"/(name+".ku")).read_text() for name in names}
    with tempfile.TemporaryDirectory(prefix="ku-http-main-") as temp:
        root = Path(temp)
        check_cases(root, args, probe_tools(root, args, modules))


if __name__ == "__main__":
    main()
