#!/usr/bin/env python3
"""Verify an installed Task client compiler after relocation. Only link the test client."""
import argparse
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
sys.dont_write_bytecode=True
from copy_task_http import LIB,check,digest,verify_bundle,tool_sources

MODULE=Path('bootstrap/stage5')


def run(cwd,*args,reject=False):
    result=subprocess.run(args,cwd=cwd,capture_output=True,stdin=subprocess.DEVNULL,timeout=140)
    if reject:
        check(result.returncode==1 and result.stderr and not result.stdout,
              ('expected rejection',result.returncode,result.stderr[:320]))
        return result.stderr
    check(result.returncode==0,(args,result.returncode,result.stderr[:750]))
    return result.stdout


def identity(stage,private):
    tool=stage/'bin/ku-stage5'
    stage5=stage/MODULE
    record=verify_bundle(stage5/'runtime/task-http')
    sums=stage/'sha256.json'
    chain=stage5/'chain.json'
    if private:
        check(not os.path.lexists(sums) and not os.path.lexists(chain) and digest(tool)==private,
              'private mode requires a matching diagnostic launcher without a publication receipt')
        return 'private'
    tool_sources(stage5/'task_http')
    files=json.loads(sums.read_bytes())
    for key in ('bin/ku-stage5','bin/ku-graph','bin/ku-bootstrap','bin/ku-flow','bootstrap/stage5/chain.json'):
        check((stage/key).resolve()==stage/key and files[key]==digest(stage/key),'ledger mismatch '+key)
    for root in ('bin/ku-runtime.d',MODULE/'driver',MODULE/'task_http',MODULE/'runtime/task-http'):
        for item in (stage/root).rglob('*'):
            check(not item.is_symlink(),'unexpected symlink '+str(item))
            if item.is_file():
                check(files[item.relative_to(stage).as_posix()]==digest(item),'component ledger mismatch')
    receipt=json.loads(chain.read_bytes())
    check(receipt['task_http']==record and receipt['launcher_sha256']==digest(tool),'stale task delivery record')
    return 'installed'


def verify(args,temp):
    stage=args.stage.resolve(strict=True)
    mode=identity(stage,args.private_launcher_sha256)
    exercise(args,temp,stage,mode,verify_bundle)


def exercise(args,temp,stage,mode,component_identity):
    # Copy only the files needed by the installed launcher. Leave the
    # original image intact, including when testing failure paths.
    image=temp/'moved compiler'
    shutil.copytree(stage/'bin',image/'bin',symlinks=True)
    for name in ('runtime','core'):
        shutil.copytree(stage/MODULE/name,image/MODULE/name,symlinks=True)
    root=image/MODULE/'runtime/task-http'
    check(component_identity(root)==component_identity(stage/MODULE/'runtime/task-http'),'bundle did not relocate')
    driver=image/'bin/ku-stage5'
    input_dir=temp/'source'
    input_dir.mkdir()
    source=args.source.read_bytes()
    entry=input_dir/args.source.name
    entry.write_bytes(source)
    opts=[entry.name,'--root','.']
    raw=temp/'independent'
    raw.mkdir()
    (raw/'mode').write_text('declared')
    (raw/'module.ku').write_bytes(source)
    declared=run(raw,image/'bin/ku-flow')
    (raw/'declared.ir').write_bytes(declared)
    shutil.copytree(root/'runtime',raw/'runtime')
    reference=run(raw,root/'generator')
    if args.reference:
        check(args.reference.read_bytes()==reference,'reference C differs')
    emission=temp/'C'
    run(input_dir,driver,'emit-c',*opts,'-o',emission)
    provider=emission/'provider-0000/emitted.c'
    plan=json.loads((emission/'link-plan.json').read_bytes())
    unit,=plan['providers']
    check(plan['operations']=={entry.name:[json.loads(x) for x in declared.splitlines()]},'declaration drift')
    check(unit['unit']['mode']=='http-task-client' and plan['http_client_calls'] and
          provider.read_bytes()==reference and unit['c_sha256']==digest(provider),'task binding mismatch')
    real=shutil.which(args.cc)
    check(real is not None,'missing selected C compiler')
    # Capture the exact invocation, then exec the original C compiler.
    trace=temp/'compile.flags'
    cc=temp/'record-cc'
    cc.write_text('#!/bin/sh\nset -eu\nprintf "%s\\000" "$@" >> '+shlex.quote(str(trace))+
                  '\nexec '+shlex.quote(str(Path(real).absolute()))+' "$@"\n')
    cc.chmod(0o700)
    app=temp/'client'
    run(input_dir,driver,'build',*opts,'--cc',cc,'-o',app)
    flags=trace.read_bytes().decode().split('\0')[:-1]
    archive=root/'sdk'/LIB
    expected='-O2' if args.release else '-O0'
    check(app.is_file() and os.access(app,os.X_OK) and flags[:3]==['-std=c11',expected,'-pthread'] and
          [f for f in flags if f.startswith('-O')]==[expected] and
          flags[-4:]==['-lm',str(archive),'-lc','-liconv'] and
          [f for f in flags if f.startswith('-l')]==['-lm','-lc','-liconv'],'task link contract')
    print(mode,'relocated',digest(driver),'C',digest(provider),'flags',expected,'linked only',digest(app),flush=True)
    trace.unlink()
    hidden=temp/'hidden.a'
    archive.rename(hidden)
    refused=temp/'should-not-exist'
    message=run(input_dir,driver,'build',*opts,'--cc',cc,'-o',refused,reject=True)
    check(b'task client installed component mismatch' in message and
          (not args.release or LIB.encode() in message) and not trace.exists() and not os.path.lexists(refused),
          ('missing archive not rejected before compilation',message[:500]))
    hidden.rename(archive)
    hidden_tool=temp/'hidden-tool'
    root.rename(hidden_tool)
    ordinary=temp/'ordinary'
    ordinary.mkdir()
    (ordinary/'main.ku').write_text('fn main():null! { return ok(null) }\n')
    run(ordinary,driver,'build','main.ku','--root','.','--cc',cc,'-o',temp/'ordinary-program')
    check(LIB.encode() not in trace.read_bytes() and b'task-http' not in trace.read_bytes(),
          'ordinary application acquired a task dependency')
    err=run(input_dir,driver,'check',*opts,reject=True)
    check(b'task client installed component mismatch' in err,'missing tool silently replaced')
    check(entry.read_bytes()==args.source.read_bytes()==source,'input changed')
    print('missing library and missing tool rejected, ordinary program links without component',flush=True)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--stage',type=Path,required=True)
    parser.add_argument('--source',type=Path,required=True,help='closed async HTTP client module')
    parser.add_argument('--reference',type=Path)
    parser.add_argument('--cc',default='clang')
    parser.add_argument('--release',action='store_true')
    parser.add_argument('--private-launcher-sha256',help='diagnostic images only. Never accepts an installed receipt')
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='task-client-') as path:
        verify(args,Path(path).resolve())


if __name__=='__main__':
    main()
