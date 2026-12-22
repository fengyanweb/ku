"""Stage the optional PG driver from either a checked receipt or a service build.

No compiler is launched. The installed Ku driver and service generator run without
a Python package, compiler checkout, interpreter or Runner.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import tempfile


HERE = Path(__file__).resolve().parent


def need(ok, reason):
    if not ok:
        raise ValueError(reason)


def sha(path):
    need(path.is_file() and path.resolve(strict=True) == path, path)
    h = hashlib.sha256()
    with path.open('rb') as src:
        for chunk in iter(lambda: src.read(131072), b''):
            h.update(chunk)
    return h.hexdigest()


def inventory(root):
    need(root.is_dir() and root.resolve(strict=True) == root, root)
    files = {}
    for path in sorted(root.rglob('*')):
        need(not path.is_symlink(), ('symlink', path))
        if not path.is_dir():
            files[path.relative_to(root).as_posix()] = sha(path)
    return files


def load(path, pin):
    need(sha(path) == pin, ('wrong SHA256', path))
    raw = path.read_bytes()
    need(hashlib.sha256(raw).hexdigest() == pin, ('input changed', path))
    return json.loads(raw)


def replace(path, old, new, count=1):
    text = path.read_text()
    need(text.count(old) == count, ('driver changed', path, old))
    path.write_text(text.replace(old, new))
def prepend(path,text):
    path.write_text(text+'\n'+path.read_text())
def patch(src):
    # Keep the original http_client_calls, service route IR and caller ABI.
    # Select by the declaration graph, not by file name or request path.
    n=src/'numeric_module.ku'
    prepend(n,'import { PgServiceUnits } from "./pg_runtime.ku"')
    guard="""    if (pgService) {
        serviceUnits=PgServiceUnits(file,path,source,core,work)?
        if (serviceUnits.len()!=0) return ok(serviceUnits)
    }
"""
    for scratch in ('numeric','http-declared'):
        anchor='    scratch = work.clone()+"/numeric"' if scratch=='numeric' else '    scratch=work.clone()+"/http-declared"'
        replace(n,anchor,'    pgService=httpText && text.contains("pg") && text.contains("listen")\n'+anchor)
    for anchor in ('    if (service) {','    Run([bin.clone()+"/ku-flow"],scratch,file,60)?\n    if (client) {'):
        if anchor.startswith('    Run'):
            replace(n,anchor,anchor.split('\n')[0]+'\n'+guard+'    if (client) {')
        else:replace(n,anchor,guard+anchor)
    p=src/'task_runtime.ku'
    replace(p, 'readTaskSource(', 'ReadTaskSource(', 3)
    p.write_text(p.read_text()+r'''
fn IsPgService(&unit:Unit):bool {
    return unit.decl.symbol=="ku_stage_task_entry" && !unit.builtin && unit.decl.name=="main" &&
        unit.plan.starts_with("{\"schema\":\"ku-bootstrap-link-plan-v1\",\"mode\":\"http-task-pg\",")
}

fn IsHostedTask(&unit:Unit):bool {
    return IsTaskClient(unit) || IsPgService(unit)
}
''')
    for app in ('wrapper','link','ir'):
        p=src/(app+'.ku')
        if app=='ir':
            replace(p,'import { IsTaskClient,','import { IsTaskClient, IsHostedTask,')
            replace(p,'if (IsTaskClient(units[j]))','if (IsHostedTask(units[j]))')
        else:
            replace(p, 'IsTaskClient', 'IsHostedTask', 3 if app == 'wrapper' else 2)
    p=src/'main.ku'
    prepend(p,'import { CompilePgService } from "./pg_runtime.ku"')
    replace(p,'import { IsTaskClient,','import { IsPgService, IsTaskClient,')
    replace(p,'            if (IsTaskClient(units[0])) {','''            if (IsPgService(units[0])) {
                if (extra!=0 || paths.len()!=1 || units.len()!=1) fail "PG service requires a closed module"
                CompilePgService(p.core,dest,Folder(dest,0)+"/unit.c",options.cc,options.output)?
            } else if (IsTaskClient(units[0])) {''')
    shutil.copyfile(HERE/'pg_runtime.ku',src/'pg_runtime.ku')

def lock(dest,lib,exe,rt):
    config=json.loads((rt/'pg-runtime.json').read_bytes())
    files=config['files']
    need(config['abi']==1 and config['profile']=='stage5-http-pg','PG profile')
    need(set(files)=={f.name for f in rt.iterdir()}-{'pg-runtime.json'},'unbound file')
    libname=str(lib)
    need(re.fullmatch(r"/[a-zA-Z0-9/ _@.+\-]+",libname) and lib.name.startswith('libpq.'),'libpq path')
    listing=[]
    headers=[]
    rest=[]
    for key,digest in sorted(files.items()):
        need(re.fullmatch(r'[a-zA-Z0-9_.-]+',key) and sha(rt/key)==digest,key)
        listing.append(key)
        stmt='    verify(base.clone()+"/'+key+'","'+digest+'")?\n'
        (headers if key.endswith('.h') else rest).append(stmt)
    need({'pg-ops.h','pg-platform.h','pg-base.h','pg-bridge.h'}.issubset(files),'missing headers')
    s='''import { fs } from "std"
import { Real, FileDigest } from "./host.ku"

fn verify(&path:str,&digest:str):null! {
    if (!fs.is_file(path.clone()) || Real(path)?!=path || FileDigest(path)?!=digest)
        fail "PG component mismatch "+path.clone()
    return ok(null)
}

fn PgInventory():[str] {
    return '''+json.dumps(listing)+'''
}

fn PgLibrary():str {
    return '''+json.dumps(libname)+'''
}

fn CheckPgHeaders(&base:str):null! {
'''+''.join(headers)+'''    return ok(null)
}

fn VerifyPgInstall(&root:str):null! {
    base=root.clone()+"/runtime"
    CheckPgHeaders(base)?
'''+''.join(rest)+'''    verify(root.clone()+"/generator","'''+sha(exe)+'''")?
    verify(PgLibrary(),"'''+sha(lib)+'''")?
    return ok(null)
}
'''
    dest.write_text(s)

def receipt(path, seal):
    record = load(path, seal)
    need(record['full'] is True and record['link'] is True, 'incomplete service proof')
    for key in ('executable', 'emit', 'libpq', 'seal', 'generated'):
        need(re.fullmatch('[0-9a-f]{64}', record[key]), ('invalid receipt field', key))
    return record


def inputs(a):
    """Separate an archived full-service proof from newly packaged components."""
    if a.build:
        need(not any((a.project_lock, a.project_sha, a.emitter_sha, a.runtime,
                      a.lib_sha, a.receipt)), 'portable arguments with --build')
        build = a.build.absolute()
        rec = receipt(build / 'receipt.json', a.seal)
        need(sha(build / 'service.c') == rec['generated'] and
             sha(build / 'service') == rec['executable'], 'invalid service proof')
        return (build / 'pg-emit', build / 'runtime', build / 'pg-runtime.json',
                rec['emit'], rec['libpq'], rec['seal'], {'service': a.seal})

    need(all((a.project_lock, a.project_sha, a.runtime, a.emitter_sha, a.lib_sha)),
         'service-build needs project-lock, project-sha, runtime, emitter-sha and lib-sha')
    build = a.service_build.absolute()
    spec = load(a.project_lock.absolute(), a.project_sha)
    staged = spec['profiles']['service']['assembly']['staged']
    need(spec['version'] == 1 and inventory(build / 'project') == staged,
         'staged project does not match the locked service profile')
    for name, pin in spec['shared'].items():
        if name.startswith('driver/'):
            need(sha(a.driver / name[len('driver/'):]) == pin, ('shared driver changed', name))

    runtime = a.runtime.absolute()
    need(bool(a.receipt) == bool(a.seal), 'use --receipt together with --seal')
    # A freshly built emitter is not an archived application verification.
    identity = {'service_build': {'project': a.project_sha, 'emit': a.emitter_sha,
                                  'libpq': a.lib_sha, 'runtime': spec['runtime']}}
    if a.receipt:
        rec = receipt(a.receipt.absolute(), a.seal)
        need((rec['emit'], rec['libpq'], rec['seal']) ==
             (a.emitter_sha, a.lib_sha, spec['runtime']), 'different service receipt')
        identity = {'service': a.seal}
    return (build / 'service-emit', runtime, runtime / 'pg-runtime.json',
            a.emitter_sha, a.lib_sha, spec['runtime'], identity)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    modes = cli.add_mutually_exclusive_group(required=True)
    modes.add_argument('--build', type=Path, help='archived service proof directory')
    modes.add_argument('--service-build', type=Path, help='output of build_service.sh service')
    for key in ('receipt', 'project-lock', 'runtime'):
        cli.add_argument('--' + key, type=Path)
    for key in ('driver', 'lib', 'out'):
        cli.add_argument('--' + key, type=Path, required=True)
    for key in ('seal', 'project-sha', 'emitter-sha', 'lib-sha'):
        cli.add_argument('--' + key, metavar='SHA256')
    a = cli.parse_args()
    a.driver = a.driver.absolute()
    a.lib = a.lib.resolve(strict=True)
    emitter, runtime, manifest, emitter_pin, lib_pin, runtime_pin, meta = inputs(a)
    need(sha(emitter) == emitter_pin and os.access(emitter, os.X_OK), 'service emitter')
    need(not os.path.lexists(emitter.parent / 'ku-runtime.d'), 'non-standalone generator')
    need(sha(a.lib) == lib_pin, 'wrong libpq')
    config = load(manifest, runtime_pin)
    files = dict(config['files'])
    need('pg-runtime.json' not in files, 'invalid PG inventory')
    if manifest.parent == runtime:
        files[manifest.name] = runtime_pin
    need(inventory(runtime) == files, 'changed runtime tree')
    original = inventory(a.driver)
    need({'ku.mod', 'ku.lock', 'src/ku.interop', 'src/main.ku'} <= original.keys(),
         'missing driver files')
    need(not {'src/pg_runtime.ku', 'src/pg_install.ku'} & original.keys(),
         'use the unmodified driver')
    overlay = sha(HERE / 'pg_runtime.ku')
    out = a.out.absolute()
    need(out.resolve() == out and not os.path.lexists(out), ('need fresh output', out))
    for root in (emitter.parent, runtime, a.driver):
        need(root not in out.parents, ('output inside input', root))

    with tempfile.TemporaryDirectory(dir=out.parent) as temp:
        image = Path(temp) / 'image'
        image.mkdir(mode=0o700)
        driver = image / 'driver'
        shutil.copytree(a.driver, driver)
        need(inventory(driver) == original, 'changed driver copy')
        src = driver / 'src'
        patch(src)
        need(sha(src / 'pg_runtime.ku') == overlay, 'changed PG driver')
        comp = image / 'task-pg'
        comp.mkdir()
        shutil.copy(emitter, comp / 'generator')
        shutil.copytree(runtime, comp / 'runtime')
        if manifest.parent != runtime:
            shutil.copyfile(manifest, comp / 'runtime/pg-runtime.json')
        files['pg-runtime.json'] = runtime_pin
        need(sha(comp / 'generator') == emitter_pin and
             inventory(comp / 'runtime') == files, 'changed while copying installation')
        lock(src / 'pg_install.ku', a.lib, comp / 'generator', comp / 'runtime')
        need(inventory(a.driver) == original and sha(a.lib) == lib_pin and
             sha(emitter) == emitter_pin, 'build inputs changed')
        meta['inputs'] = inventory(image)
        (image / 'manifest.json').write_text(json.dumps(meta, sort_keys=True, indent=2))
        need(not os.path.lexists(out), 'output already exists')
        image.rename(out)
    print(sha(out / 'manifest.json'))


if __name__ == '__main__':
    main()
