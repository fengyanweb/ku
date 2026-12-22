#!/usr/bin/env python3
"""Install the optional, sealed Task client compiler. Never execute vendor metadata."""
from __future__ import annotations

import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import sys
import tempfile

HERE=Path(__file__).resolve().parent
CLIENT=HERE/'task_http'
TARGET='aarch64-apple-darwin'
SOURCE='36a1027f17386ee56455c2ed50f6db1572e8da14a9531a65e54fab506a82a35b'
CLI='12db855664cbbb091676a4d6ae785a2852b62cd1aa424dd61d2f0ccebf20ebce'
TOOL='a6aafd9cdf6046578c0a457875668db35db72f1b9118523f131d48e42ad90f92'
BRIDGE='ku-runtime.d/interop/bedf84fc74f1e025312bad0627f5785c50dba03122fb8249b1cb58ac14753758/libku_bridge.dylib'
DYLIB='82d55145d6cfbcc803b98baaee6988baee808222194cc63cf3cff4418f53bbc7'
TEMPLATES='7fda906d078e9aaab3cb1582201660fff852bbed17da9292b218ad3d2de60b11'
SDK='41675666ca2c7751af9527bd06924254db1b434ea8e2cfd869069dbc50dbb632'
ARCHIVE='3b825d91bc3a929fd34c7f3f190663421e2e6572d5372ee3e48063e1db2ad514'
LIB='libku_native_http_client.a'
HEADER='ku_native_http_client.h'
LOCK='1e80bea0fe7652ae67e1380c20dee721efb7c606d861bb6b41fb17b0f5f93de4'
LIFECYCLE='f0c2cd9f7e5a763709e77c9c3ecf894ed5cbb5039a1951f8ec437e26e16e40c6'


def check(ok,why):
    if not ok:
        raise ValueError('Task HTTP: '+str(why))


def digest(path):
    h=sha256()
    with path.open('rb') as source:
        for block in iter(lambda:source.read(131072),b''):
            h.update(block)
    return h.hexdigest()


def checked(path,expected,*,limit=1000000,size=None):
    try:
        data=path.lstat()
    except FileNotFoundError:
        raise ValueError('Task HTTP: missing required file '+str(path)) from None
    check(stat.S_ISREG(data.st_mode) and path.resolve()==path and 0<data.st_size<=limit,
          'expected bounded regular file '+str(path))
    check((size is None or data.st_size==size) and digest(path)==expected,'identity mismatch '+str(path))
    return path


def names(root):
    result=set()
    for p in root.rglob('*'):
        check(not p.is_symlink() and (p.is_file() or p.is_dir()),'invalid entry '+str(p))
        if p.is_file():
            result.add(p.relative_to(root).as_posix())
    return result


def tool_sources(client):
    lines=checked(client/'source.sha256',SOURCE).read_text().splitlines()
    files={k:v for v,k in (row.split('  ') for row in lines)}
    check(names(client/'consumer')==set(files),'generator source closure')
    for name,value in files.items():
        checked(client/'consumer'/name,value)
    checked(client/'runtime.sha256',LOCK)
    checked(client/'lifecycle.c.in',LIFECYCLE)
    return files


def copy_sources(stage):
    # Always ship the reproducible Ku sources. A previously installed
    # binary is never inherited from a stage being repackaged.
    files=tool_sources(CLIENT)
    dest=stage/'task_http'
    dest.mkdir()
    for key in ('source.sha256','runtime.sha256','lifecycle.c.in','rebuild_runtime.py','README.md',
                *('consumer/'+k for k in files)):
        item=CLIENT/key
        check(item.is_file() and item.resolve()==item,'unexpected source '+key)
        (dest/key).parent.mkdir(exist_ok=True,parents=True)
        shutil.copyfile(item,dest/key)
    tool_sources(dest)


def verify_tool(root):
    binary=checked(root/'generator',TOOL,limit=16*1024*1024)
    check(os.access(binary,os.X_OK),'generator is not executable')
    refs=set(re.findall(rb'ku-runtime[.]d/interop/[a-f0-9]{64}/libku_bridge[.]dylib',binary.read_bytes()))
    check(refs=={BRIDGE.encode()},'generator has a different bridge locator')
    checked(root/BRIDGE,DYLIB,limit=16*1024*1024)


def verify_templates(path):
    obj=json.loads(checked(path/'manifest.json',TEMPLATES).read_bytes())
    check(obj['schema']==1 and obj['lock']==LOCK and obj['abi'][-1]==LIFECYCLE,'runtime source lock')
    check(names(path)==set(obj['files'])|{'manifest.json'},'unexpected runtime files')
    for key,expected in obj['files'].items():
        checked(path/key,expected)
    return obj['files']


def sdk_files(sdk,flat):
    manifest=json.loads(checked(sdk/'manifest.json',SDK).read_bytes())
    spec=manifest['archive']
    check(manifest['target']==TARGET and manifest['abi_version']==1 and spec['name']==LIB and
          spec['sha256']==ARCHIVE and manifest['native_static_libs']['tokens']==
          ['-lc','-lm','-liconv','-lSystem','-lc','-lm'],'invalid target or native link contract')
    result={'manifest.json':sdk/'manifest.json'}
    result[LIB]=checked(sdk/LIB if flat else sdk/'lib'/LIB,ARCHIVE,size=spec['size'],limit=128*1024*1024)
    for row in manifest['licenses']:
        key=row['name']
        result[key]=checked(sdk/key,row['sha256'],size=row['size'])
    if not flat:
        spec=manifest['header']
        check(spec['name']==HEADER,'unexpected SDK header')
        checked(sdk/'include'/HEADER,spec['sha256'],size=spec['size'])
    return result


def verify_bundle(root):
    verify_tool(root)
    fragments=verify_templates(root/'runtime')
    sdk=sdk_files(root/'sdk',True)
    expected={'generator',BRIDGE,'runtime/manifest.json'}|{'runtime/'+k for k in fragments}|{'sdk/'+k for k in sdk}
    check(names(root)==expected,'bundle file set')
    return {'schema':1,'target':TARGET,'generator':TOOL,'source_lock':SOURCE,
            'bridge':DYLIB,'runtime_manifest':TEMPLATES,'sdk_manifest':SDK,'archive':ARCHIVE,
            'files':len(expected),'bytes':sum((root/key).stat().st_size for key in expected)}


def copy_bundle(source,dest):
    check(platform.system()=='Darwin' and platform.machine()=='arm64','requires native arm64 macOS')
    check(source.absolute()==source.resolve(strict=True),'expected physical bundle location')
    source=source.resolve()
    record=verify_bundle(source)
    check(not dest.resolve().is_relative_to(source),'destination inside package')
    shutil.copytree(source,dest,symlinks=True)
    check(verify_bundle(dest.resolve())==record,'staged component changed')
    return record


def generator_environment(temp):
    # Stage0 links this private Mach-O bridge in a randomly named directory.
    # Only its LC_ID_DYLIB needs a deterministic name. Keep compiler probes,
    # the generated bridge locator, target and all code generation flags.
    cc=temp/'ku-stage5-bridge-cc'
    cc.write_text("""#!/bin/sh
set -eu
for arg in "$@"; do
    if [ "$arg" = -dynamiclib ]; then
        exec /usr/bin/clang "$@" -Wl,-install_name,@rpath/libku_bridge.dylib
    fi
done
exec /usr/bin/clang "$@"
""")
    cc.chmod(0o700)
    # The compiler spelling is part of the Ku bridge key. Never put the
    # temporary build root in it or expose the override outside the child.
    path=str(temp.resolve())+os.pathsep+os.environ.get('PATH',os.defpath)
    return dict(os.environ, KU_INTEROP_CC=cc.name, PATH=path)


def build_generator(ku,temp):
    checked(ku,CLI,limit=64*1024*1024)
    tool_sources(CLIENT)
    project=temp/'consumer'
    shutil.copytree(CLIENT/'consumer',project)
    target=temp/'stage0-built'
    env=generator_environment(temp)
    subprocess.run([ku,'i','--locked'],cwd=project,env=env,check=True,timeout=60,stdin=subprocess.DEVNULL)
    subprocess.run([ku,'build','--offline','--release','src/main.ku','-o',target],
                   cwd=project,env=env,check=True,timeout=140,stdin=subprocess.DEVNULL)
    for key,value in tool_sources(CLIENT).items():
        checked(project/key,value)
    target.rename(temp/'generator')
    verify_tool(temp)
    return temp


def assemble(ku,templates,tool,out):
    check(platform.system()=='Darwin' and platform.machine()=='arm64','requires native arm64 macOS')
    checked(ku,CLI,limit=64*1024*1024)
    verify_templates(templates)
    sdk=ku.parent/'native-http/v1'/TARGET
    sdk_items=sdk_files(sdk,False)
    check((templates/'client.h').read_bytes().count((sdk/'include'/HEADER).read_bytes())==1,'header differs')
    check(not os.path.lexists(out),'output already exists')
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        root=Path(tmp).resolve()
        if tool is None:
            tool=build_generator(ku,root)
        verify_tool(tool)
        dest=root/'bundle'
        (dest/BRIDGE).parent.mkdir(parents=True)
        for key in ('generator',BRIDGE):
            shutil.copy2(tool/key,dest/key)
        shutil.copytree(templates,dest/'runtime',symlinks=True)
        (dest/'sdk').mkdir()
        for key,original in sdk_items.items():
            shutil.copy2(original,dest/'sdk'/key)
        record=verify_bundle(dest)
        check(not os.path.lexists(out),'output appeared while staging')
        dest.rename(out)
    return record


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    mode=parser.add_mutually_exclusive_group(required=True)
    mode.add_argument('--verify',type=Path,help='inspect a relocated component without executing it')
    mode.add_argument('--tool',type=Path,help='directory with the approved Ku generator and sibling bridge')
    mode.add_argument('--build-tool',action='store_true',help='explicitly rebuild and compare the Ku generator')
    parser.add_argument('--runtime',type=Path,help='rebuilt static templates')
    parser.add_argument('--ku',type=Path,help='approved SDK CLI')
    parser.add_argument('--out',type=Path)
    args=parser.parse_args()
    if args.verify:
        record=verify_bundle(args.verify.absolute())
    else:
        check(args.runtime and args.ku and args.out,'require --runtime, --ku and --out')
        tool=args.tool.absolute() if args.tool else None
        record=assemble(args.ku.resolve(strict=True),args.runtime.absolute(),tool,args.out.absolute())
    print(json.dumps(record,sort_keys=True))


if __name__=='__main__':
    try:
        main()
    except (ValueError,OSError,KeyError,subprocess.CalledProcessError) as error:
        sys.exit(str(error))
