#!/usr/bin/env python3
"""Exercise the genuine Ku plan parser and wrapper against a provider and damaged copies."""
import argparse
import copy
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

ENTRY = '''import { fs } from "std"
import { ParseUnit } from "./plan.ku"
import { Wrapper } from "./wrapper.ku"

fn main():null! {
    u = ParseUnit(fs.read("plan")?, fs.read("unit")?)?
    text = Wrapper(u, [u.clone()], false)?
    println(text)
    return ok(null)
}
'''


def invoke(root, *cmd, reject=None):
    result = subprocess.run(cmd, cwd=root, capture_output=True, timeout=70,
                            stdin=subprocess.DEVNULL)
    if reject is not None:
        if result.returncode != 1 or result.stdout or reject not in result.stderr:
            raise AssertionError((reject, result.returncode, result.stdout[:80], result.stderr[:256]))
    elif result.returncode or result.stderr:
        raise AssertionError((cmd, result.returncode, result.stderr[:320]))
    return result.stdout


def check(root, stage, ku):
    producer = stage/'bin/ku-bootstrap'
    (root/'main.ku').write_text('fn Pass(row:KuValue):KuValue! { return ok(row) }\n')
    (root/'modules.txt').write_text('main.ku\n')
    plan = json.loads(invoke(root, producer, 'emit-unit-plan', 'modules.txt', 'Pass'))
    code = invoke(root, producer, 'emit-unit', 'modules.txt', 'Pass')
    origin = Path(__file__).resolve().parents[1]
    for file in ['ku.mod', 'ku.lock']:
        shutil.copyfile(origin/file, root/file)
    shutil.copytree(origin/'src', root/'src', ignore=shutil.ignore_patterns('main.ku'))
    (root/'src/main.ku').write_text(ENTRY)
    exe = root/'check-abi'
    invoke(root, ku, 'i', '--locked')
    invoke(root, ku, 'build', '--offline', '--release', '-o', exe)
    # Ku resolves relative fs operations from the package source root.
    (root/'src/unit').write_bytes(code)
    (root/'src/plan').write_text(json.dumps(plan))
    checked = invoke(root, exe)
    if b'ku_checked_json_result_layout' not in checked or b'offsetof(KuLJResult_kuvalue, value)' not in checked:
        raise AssertionError(checked[-250:])
    errors = b'expected a KuValue parameter or checked KuValue result'
    for which, field, value in [
        ('param', 'c_type', 'KuLJResult_kuvalue'),
        ('result', 'source_name', 'str'),
        ('result', 'c_type', 'KuLJValue'),
        ('result', 'kind', 'Struct'),
    ]:
        changed = copy.deepcopy(plan)
        sig = changed['export']['signature']
        target = sig['result'] if which == 'result' else sig['parameters'][0]
        target[field] = value
        (root/'src/plan').write_text(json.dumps(changed))
        invoke(root, exe, reject=errors)
    (root/'src/plan').write_text(json.dumps(plan))
    (root/'src/unit').write_bytes(code.replace(b'#include "linked_json.h"', b''))
    invoke(root, exe, reject=b'checked KuValue requires linked_json.h')
    print('real checked result carrier verified, four damaged plans and a missing header rejected')


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('stage', type=Path)
    cli.add_argument('--ku', required=True, type=Path)
    args = cli.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        check(Path(folder), args.stage.resolve(strict=True), args.ku.resolve(strict=True))
