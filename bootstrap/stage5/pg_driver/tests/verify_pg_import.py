"""Exercise the installed selector against the same standalone Ku emitter.

No linker, HTTP listener, database or Rust tool is needed. Each input is a
separate, private copy. Never touch the original example or installed tools.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

sys.dont_write_bytecode = True
from entry_fixtures import APP, TREE, digest, execute, replace_once, require


DIRECT = 'import pg from "std.pg"'
NAMED = 'import { pg } from "std"'
PAIR = DIRECT + '\nimport json from "std.json"'
MISSING = b'PG component mismatch'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('stage', 'source', 'out'):
        parser.add_argument('--' + name, type=Path, required=True)
    parser.add_argument('--driver-sha', required=True)
    parser.add_argument('--before', action='store_true', help='require the unmodified selector failure')
    args = parser.parse_args()
    stage = args.stage.resolve(strict=True)
    original = args.source.read_bytes()
    require(digest(original) == APP, 'wrong example')
    source = original.decode()
    named = replace_once(source, DIRECT, NAMED)
    out = args.out.absolute()
    require(out.resolve() == out and stage not in out.parents, out)
    out.mkdir(mode=0o700)
    image = out / 'compiler'
    shutil.copytree(stage, image)
    driver = image / 'bin/ku-stage5'
    require(digest(driver.read_bytes()) == args.driver_sha, 'driver mismatch')
    component = image / 'bootstrap/stage5/runtime/task-pg'
    flow = image / 'bin/ku-flow'
    emitter = component / 'generator'
    identities = {p: digest(p.read_bytes()) for p in (driver, flow, emitter)}
    jobs = out / 'tmp'
    tools = out / 'empty'
    jobs.mkdir()
    tools.mkdir()
    env = dict(PATH=str(tools), HOME=str(out), TMPDIR=str(jobs), LC_ALL='C')
    facts = {}

    def emit(label, text, error=None):
        case = out / label
        case.mkdir()
        entry = case / 'app.ku'
        entry.write_bytes(text.encode())
        result = case / 'emission'
        proc = subprocess.run([driver, 'emit-c', entry.name, '--root', '.', '-o', result],
                              env=env, cwd=case, stdin=subprocess.DEVNULL, capture_output=True, timeout=175)
        (case / 'stderr').write_bytes(proc.stderr)
        require(entry.read_bytes() == text.encode() and not list(jobs.iterdir()), ('leak or mutation', label))
        require(not proc.stdout, (label, proc.stdout[:120]))
        facts[label] = {'input': digest(entry.read_bytes()), 'rc': proc.returncode}
        if error is not None:
            require(proc.returncode == 1 and proc.stderr and not os.path.lexists(result),
                    (label, proc.returncode, proc.stderr[:240]))
            if error == 'not-selected':
                require(MISSING not in proc.stderr and b'ku-stage5:' in proc.stderr,
                        ('incorrect PG dispatch', label, proc.stderr[:240]))
            else:
                require(error in proc.stderr, (label, error, proc.stderr[:240]))
            return None
        require(not proc.returncode and not proc.stderr, (label, proc.returncode, proc.stderr[:240]))
        return result

    def positive(label, text, before=False):
        # Emitting from the independently read declared IR proves the checked
        # PG lowering accepts this spelling even if the driver misses it.
        ref = out / (label + '-reference')
        ref.mkdir()
        (ref / 'mode').write_text('declared')
        (ref / 'module.ku').write_bytes(text.encode())
        ir = execute(ref, flow)
        require((digest(ir) == TREE) == (text == source), 'declared input drift')
        (ref / 'declared.ir').write_bytes(ir)
        shutil.copytree(component / 'runtime', ref / 'runtime')
        expected = execute(ref, emitter)
        require((ref / 'declared.ir').read_bytes() == ir, 'emitter changed input')
        failure = b'object field must be a scalar or nested literal' if before else None
        result = emit(label, text, failure)
        facts[label].update(ir=digest(ir), c=digest(expected))
        if not before:
            plan = json.loads((result / 'link-plan.json').read_bytes())
            provider, = plan['providers']
            require(provider['unit']['mode'] == 'http-task-pg' and
                    plan['operations'] == {'app.ku': [json.loads(x) for x in ir.splitlines()]} and
                    len(plan['http_route_statements']) == 5 and provider['c_sha256'] == digest(expected) and
                    (result / 'provider-0000/emitted.c').read_bytes() == expected, ('wrong lowering', label))
        return expected

    baseline = positive('namespace', source)
    require(positive('named', named, args.before) == baseline, 'changed C for identical declarations')
    if not args.before:
        positive('short', replace_once(source, DIRECT, 'import "std.pg"'))
        for tag, names in [('first', 'pg, json'), ('last', 'json, pg')]:
            positive(tag, replace_once(source, PAIR, 'import { ' + names + ' } from "std"'))
        # pgRoot and all namespace checks must agree on std imports,
        # including namespaces used only while reading the config.
        http = 'import http from "std.http"'
        fs = 'import "std.fs"'
        string = 'import string from "std.string"'
        imports = '\n'.join([http, PAIR, string, fs])
        for label, line in [('http', http), ('fs', fs), ('string', string)]:
            positive(label, replace_once(source, line, 'import { ' + label + ' } from "std"'))
        positive('combined', replace_once(source, http + '\n' + DIRECT, 'import { http, pg } from "std"'))
        all_std = replace_once(source, imports, 'import { pg, fs, http, json, string } from "std"')
        positive('all-std', all_std)
        emit('duplicate-fs', replace_once(source, fs, fs + '\nimport { fs } from "std"'),
             b'service import collision')
        # The existing std.string binding collides before fs resolution.
        emit('string-collision', replace_once(source, fs, 'import { string as fs } from "std"'),
             b'service import collision')
        emit('wrong-fs', replace_once(source, fs, 'import { time as fs } from "std"'),
             b'service missing import')
        emit('moved', replace_once(named, 'app.listen(address)?', 'app.listen(conninfo)?'),
             b'pg use after parameter move')
        # A missing component makes an erroneous dispatch observable even
        # when the invalid source would later be rejected by the emitter.
        detached = out / 'detached'
        component.rename(detached)
        try:
            emit('binding', named, MISSING)
            emit('both-named', all_std, MISSING)
            emit('http-alias', replace_once(source, http, 'import { http as server } from "std"'),
                 'not-selected')
            emit('alias', replace_once(named, NAMED, 'import { pg as store } from "std"'), 'not-selected')
            emit('other', replace_once(named, NAMED, 'import { time } from "std"'), 'not-selected')
            emit('receiver', replace_once(named, 'pg.client(', 'other.client('), 'not-selected')
        finally:
            detached.rename(component)
        require(positive('recovered', named) == baseline, 'failed after restoring generator')
    require(identities == {p: digest(p.read_bytes()) for p in identities} and
            args.source.read_bytes() == original, 'changed fixture or tools')
    report = dict(before=args.before, tools={p.name: sha for p, sha in identities.items()}, cases=facts)
    (out / 'pg-import.json').write_text(json.dumps(report, sort_keys=True, indent=2) + '\n')
    print('checked', len(facts), 'cases', 'before change' if args.before else 'using installed driver')


if __name__ == '__main__':
    main()
