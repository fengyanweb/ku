"""Check the normal project path and the independently lowered service in a fresh directory."""
from pathlib import Path
import argparse,hashlib,json,os,shutil,subprocess
def need(ok,why):
    if not ok:raise ValueError(why)

def raw(p,expected=None):
    need(p.is_file() and p.resolve(strict=True)==p,p)
    data=p.read_bytes()
    need(expected is None or digest(data)==expected,('digest mismatch',p))
    return data

def digest(data):return hashlib.sha256(data).hexdigest()
def sha(p):return digest(raw(p))

def main():
    ap=argparse.ArgumentParser()
    for key in ('stage','source','reference','out','cc'):
        ap.add_argument('--'+key,type=Path,required=True)
    ap.add_argument('--driver-sha',required=True)
    ap.add_argument('--c-sha',required=True)
    args=ap.parse_args()
    stage=args.stage.resolve(strict=True)
    reference=raw(args.reference.absolute(),args.c_sha)
    src=raw(args.source.resolve(strict=True),'852b427de933e872fdf0dea88aefd31d584e8317bab0b8ee9f222035cd16fb24')
    root=args.out.absolute()
    need(root.resolve()==root and stage not in root.parents,root)
    root.mkdir(mode=0o700)
    image=root/'moved stage'
    shutil.copytree(stage,image)
    driver=image/'bin/ku-stage5'
    raw(driver,args.driver_sha)
    project=root/'服务 example'
    project.mkdir()
    entry=project/'service.ku'
    entry.write_bytes(src)
    work=root/'work'
    work.mkdir()
    binpath=root/'tools'
    binpath.mkdir()
    for name in ('as','ld','xcrun','clang'):(binpath/name).symlink_to(Path('/usr/bin')/name)
    env=dict(PATH=str(binpath),HOME=str(root),TMPDIR=str(work),LC_ALL='C')
    def call(name,argv,cwd=project,err=None):
        r=subprocess.run(argv,cwd=cwd,env=env,capture_output=True,stdin=subprocess.DEVNULL,timeout=175)
        (root/(name+'.stderr')).write_bytes(r.stderr)
        (root/(name+'.stdout')).write_bytes(r.stdout)
        if err is None:
            need(not r.returncode and not r.stderr,(name,r.returncode,r.stderr[:490]))
        else:need(r.returncode==1 and not r.stdout and err in r.stderr,(name,r.returncode,r.stderr[:490]))
        need(not list(work.iterdir()),('leaked temporary',name))
        return r.stdout
    rawdir=root/'flow'
    rawdir.mkdir()
    (rawdir/'mode').write_text('declared')
    (rawdir/'module.ku').write_bytes(src)
    ir=call('declared',[image/'bin/ku-flow'],rawdir)
    need(digest(ir)=='572cb8e2ac115c3474fba65cf7ed876a3ca5af41abdbe4acc765e905e22a2528','declared IR')
    ops=[json.loads(line) for line in ir.splitlines()]
    opts=[entry.name,'--root','.']
    need(not call('check',[driver,'check',*opts]),'check output')
    plan=json.loads(call('ir',[driver,'ir',*opts]))
    output=root/'emission'
    need(not call('emit',[driver,'emit-c',*opts,'-o',output]),'emit output')
    need(plan==json.loads(raw(output/'link-plan.json')) and plan['operations']=={entry.name:ops},'IR changed')
    unit,=plan['providers']
    ref=unit['unit']['export']
    need(unit['unit']['mode']=='http-task-pg' and ref['source_name']=='main' and ref['node']==654
         and ref['source_path']==entry.name and ref['symbol']=='ku_stage_task_entry' and
         plan['http_route_statements']==[224,399,414,536,611],'unexpected PG entry or routing')
    code=raw(output/'provider-0000/emitted.c',unit['c_sha256'])
    need(code==reference and b'X(392,32) X(529,2)' in code,'typed PG handler declarations')
    cc=args.cc.resolve(strict=True)
    program=root/'service'
    build=[driver,'build',*opts,'--cc',cc,'-o']
    need(not call('build',[*build,program]) and os.access(program,os.X_OK),'executable')
    installed=image/'bootstrap/stage5/runtime/task-pg'
    header=installed/'runtime/pg-base.h'
    saved=raw(header)
    header.write_bytes(saved+b'\n')
    bad=root/'unexpected'
    try:call('header-changed',[*build,bad],err=b'PG component mismatch')
    finally:header.write_bytes(saved)
    need(not bad.exists(),'published on failure')
    ordinary=project/'ordinary.ku'
    ordinary.write_text('fn main(): null { print("ok") }\n')
    installed.rename(root/'detached')
    call('missing-return',[driver,'check',ordinary.name,'--root','.'],err=b'unsupported_linked_terminal')
    ordinary.write_text('fn main(): null { print("ok") return null }\n')
    need(not call('ordinary',[driver,'build',ordinary.name,'--root','.','--cc',cc,'-o',root/'hello']),'ordinary link')
    note=call('ordinary-run',[root/'hello'])
    need(note in (b'ok',b'ok\n'),'ordinary result')
    call('component-missing',[*build,bad],err=b'PG component mismatch')
    need(not bad.exists(),'published without generator')
    (root/'detached').rename(installed)
    need(not call('recovered',[driver,'check',*opts]),'post-error recovery')
    raw(driver,args.driver_sha)
    need(raw(entry)==src,'application changed')
    proof=dict(source=sha(entry),driver=sha(driver),flow=sha(image/'bin/ku-flow'),ir=digest(ir),c=digest(code),
               plan=sha(output/'link-plan.json'),executable=sha(program),compiler=sha(cc),runtime_failure_tests=2)
    (root/'driver-verification.json').write_text(json.dumps(proof,sort_keys=True,indent=2))
    print(proof)
if __name__=='__main__':main()
