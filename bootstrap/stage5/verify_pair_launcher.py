#!/usr/bin/env python3
"""Serial launcher compatibility/failure checks. No compile or linker needed."""
from argparse import ArgumentParser
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

PAIR, PLAN, CODE = 'emit-unit-pair', 'emit-unit-plan', 'emit-unit'

# Only the temporary launcher sees this test shim. It delegates real emissions
# and provides controlled fault injection at the file and command boundaries.
SHIM = r'''
import json, os, subprocess, sys
real = os.environ['KU_TEST_PRODUCER']
case = os.environ['KU_TEST_CASE']
cmd = [real] + sys.argv[1:]
mode = cmd[1]
if mode not in ('emit-unit-pair', 'emit-unit-plan', 'emit-unit'):
    os.execv(real, cmd)
with open(os.environ['KU_TEST_TRACE'], 'a', encoding='utf-8') as log:
    print(json.dumps([mode, cmd[3]]), file=log)
if mode != 'emit-unit-pair':
    if mode == 'emit-unit' and case == 'large-empty':
        sys.exit(0)
    if mode == 'emit-unit' and case == 'large-noisy':
        print('legacy child diagnostic', file=sys.stderr)
    os.execv(real, cmd)
if case in ('unmarked', 'stale'):
    sys.exit('unexpected pair activation')
if case == 'error':
    sys.exit('pair child failed')
if case == 'noisy':
    print('pair child diagnostic', file=sys.stderr)
if case.startswith('large'):
    sys.stdout.buffer.write(b'{}\n' + b'x' * 999998)
    sys.exit(0)
if case == 'bad-utf8':
    sys.stdout.buffer.write(b'{}\n\xff')
    sys.exit(0)
if case not in ('blank', 'no-c', 'no-lf', 'nul', 'duplicate', 'exact'):
    os.execv(real, cmd)
data = subprocess.check_output(cmd, timeout=25)
header, lf, body = data.partition(b'\n')
if not header or not lf or not body:
    sys.exit('test producer returned incomplete pair')
if case == 'blank':
    data = header + lf + b' \t\r\n'
elif case == 'no-c':
    data = header + lf
elif case == 'no-lf':
    data = header
elif case == 'nul':
    data += b'\0'
elif case == 'duplicate':
    data = data.replace(b'"schema":', b'"schema":"invalid","schema":', 1)
elif case == 'exact':
    data = data.ljust(1000000, b' ')
sys.stdout.buffer.write(data)
'''


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def files(root):
    return {p.relative_to(root).as_posix(): sha256(p.read_bytes()).hexdigest()
            for p in root.rglob('*') if p.is_file()}


def exercise(stage, work):
    tools = work / 'private' / 'bin'
    tools.mkdir(parents=True)
    originals = stage / 'bin'
    for name in ('ku-stage5', 'ku-graph', 'ku-flow'):
        shutil.copy2(originals / name, tools / name)
    if (originals / 'ku-runtime.d').is_dir():
        shutil.copytree(originals / 'ku-runtime.d', tools / 'ku-runtime.d')
    producer = originals / 'ku-bootstrap'
    require(producer.is_file(), 'missing real producer')
    test_tool = tools / 'ku-bootstrap'
    test_tool.write_text('#!' + sys.executable + '\n' + SHIM, encoding='utf-8')
    test_tool.chmod(0o700)
    proof = tools / 'ku-bootstrap.pair-v1'
    trace = work / 'calls'
    temp = work / '临时 工作'
    temp.mkdir()
    project = work / '项目'
    project.mkdir()
    entry = project / '入口 main.ku'
    entry.write_text('import model from "./model"\n'
                     'fn main(): null! { println(model.Answer()) return ok(null) }\n',
                     encoding='utf-8')
    (project / 'model.ku').write_bytes(b'fn Answer(): int { return 42 }\n')
    initial = files(project)

    def run(case, error='', check=False):
        trace.write_bytes(b'')
        dest = work / ('out-' + case)
        cmd = [tools / 'ku-stage5', 'check' if check else 'emit-c', entry, '--root', project]
        if not check:
            cmd += ['-o', dest]
        env = dict(os.environ, TMPDIR=str(temp), KU_TEST_TRACE=str(trace),
                   KU_TEST_PRODUCER=str(producer), KU_TEST_CASE=case,
                   PYTHONDONTWRITEBYTECODE='1')
        r = subprocess.run(cmd, env=env, input=b'', capture_output=True, cwd=work, timeout=90)
        require(not r.stdout and (r.returncode in (1, 2) and error.encode() in r.stderr
                if error else not r.returncode and not r.stderr),
                (case, r.returncode, r.stdout[:120], r.stderr[:480]))
        require(not any(temp.iterdir()) and not list(work.glob('.ku-*')), ('staging left behind', case))
        require(files(project) == initial, ('caller project changed', case))
        require(dest.is_dir() if not (error or check) else not os.path.lexists(dest),
                ('unexpected destination state', case))
        log = [tuple(json.loads(line)) for line in trace.read_text().splitlines()]
        return log, files(dest) if dest.is_dir() else {}

    legacy, baseline = run('unmarked')
    require(legacy == [(PLAN, 'main'), (CODE, 'main'), (PLAN, 'Answer'), (CODE, 'Answer')]
            and 'link-plan.json' in baseline, ('unexpected test path', legacy))
    proof.write_bytes(b'0' * 64 + b'\n')
    require(run('stale') == (legacy, baseline), 'unverified producer selected')
    proof.write_bytes(sha256(test_tool.read_bytes()).hexdigest().encode() + b'\n')
    normal = [(PAIR, 'main'), (PAIR, 'Answer')]
    require(run('pair') == (normal, baseline), 'single process did not preserve output')
    require(run('exact', check=True)[0] == normal, 'exact size was retried')
    large = [(mode, symbol) for symbol in ['main', 'Answer'] for mode in (PAIR, PLAN, CODE)]
    require(run('large') == (large, baseline), 'bad legacy fallback or different output')
    for case, message in [
        ('no-c', 'missing plan or C'), ('blank', 'missing plan or C'),
        ('no-lf', 'missing plan or C'), ('nul', 'unexpected NUL'),
        ('bad-utf8', 'not valid UTF-8'), ('duplicate', 'duplicate JSON field'),
        ('error', 'pair child failed'), ('noisy', 'pair child diagnostic'),
        ('large-empty', 'missing plan or C'), ('large-noisy', 'legacy child diagnostic'),
    ]:
        log, _ = run(case, message)
        expected = large[:3] if case.startswith('large') else normal[:1]
        require(log == expected, ('unexpected retry', case, log))
    print('PASS proof bound to producer, Unicode, exact bytes, limit, strict errors and cleanup')


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='ku-pair-test-') as temp:
        exercise(options.stage.resolve(strict=True), Path(temp).resolve())


if __name__ == '__main__':
    main()
