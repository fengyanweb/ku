"""Exercise the Ku-built launcher, including the bounded C interop contract.
Only the compiler and the local digest test program execute. No HTTP request.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import shutil
import tempfile

from verify_task_http import MODULE, check, identity, run

HERE = Path(__file__).resolve().parent
SOURCE = '''import { Lines, Real } from "./host.ku"
import { TaskSourceDigest, WriteTaskClient } from "./task_runtime.ku"
fn main(): null! {
    text = Lines("left", 0)?
    text += Lines("right", 0)?
    digest = TaskSourceDigest("input", text)?
    location = Real(".")?
    WriteTaskClient(location + "/written", text)?
    println(digest)
    return ok(null)
}
'''


def verify_boundaries(driver, compiler, folder):
    project = folder / 'boundary'
    project.mkdir()
    src = project / 'src'
    src.mkdir()
    for path in ('ku.mod', 'ku.lock', 'src/ku.interop', 'src/host.c', 'src/host.h',
                 'src/host.ku', 'src/sha256.c', 'src/plan.ku', 'src/common.ku',
                 'src/task_runtime.ku'):
        shutil.copyfile(HERE / 'driver' / path, project / path)
    (src / 'main.ku').write_text(SOURCE)
    exe = folder / 'validate'
    run(project, driver, 'build', 'src/main.ku', '--root', '.', '--cc', compiler, '-o', exe)
    # End each segment on a complete UTF-8 line. Split publication at a
    # character boundary in the multibyte run, not just within ASCII.
    left = ('界' * 250000 + '\n').encode()
    (folder / 'left').write_bytes(left)
    for size in (999999, 1000000, 1000001, 1280003):
        tail = b'-' * (size - len(left) - 1) + b'\n'
        data = left + tail
        (folder / 'right').write_bytes(tail)
        target = folder / 'input'
        written = folder / 'written'
        target.write_bytes(data)
        check(run(folder, exe) == sha256(data).hexdigest().encode() + b'\n', ('digest', size))
        check(written.read_bytes() == data, ('publication', size))
        written.unlink()
        target.write_bytes(data[:-2] + b'x\n')
        message = run(folder, exe, reject=True)
        reason = (b'task source digest mismatch' if size <= 1000000
                  else b'published task source differs')
        check(reason in message and not written.exists(), ('mismatch', size, message[:160]))
    for tail in (b'\0\n', b'\ntruncated', b'x' * 1000001 + b'\n'):
        target.write_bytes(left + tail)
        run(folder, exe, reject=True)
        check(not written.exists(), 'incomplete text was published')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--stage', type=Path, required=True)
    parser.add_argument('--source', type=Path, required=True)
    parser.add_argument('--private-launcher-sha256')
    parser.add_argument('--cc', default='/usr/bin/clang')
    args = parser.parse_args()
    stage = args.stage.resolve(strict=True)
    identity(stage, args.private_launcher_sha256)
    driver = stage / 'bin/ku-stage5'
    with tempfile.TemporaryDirectory(prefix='ku-task-digest-') as path:
        folder = Path(path).resolve()
        src = folder / 'source'
        src.mkdir()
        entry = args.source.name
        shutil.copyfile(args.source, src / entry)
        flags = (entry, '--root', '.')
        run(src, driver, 'check', *flags)
        plan = json.loads(run(src, driver, 'ir', *flags))
        output = folder / 'emission'
        run(src, driver, 'emit-c', *flags, '-o', output)
        value = (output / 'provider-0000/emitted.c').read_bytes()
        check(plan == json.loads((output / 'link-plan.json').read_bytes()), 'IR differs')
        item, = plan['providers']
        check(len(value) > 1000000 and item['c_sha256'] == sha256(value).hexdigest(), 'source digest')
        independent = folder / 'direct'
        independent.mkdir()
        (independent / 'mode').write_text('declared')
        shutil.copyfile(args.source, independent / 'module.ku')
        (independent / 'declared.ir').write_bytes(run(independent, stage / 'bin/ku-flow'))
        bundle = stage / MODULE / 'runtime/task-http'
        shutil.copytree(bundle / 'runtime', independent / 'runtime')
        check(run(independent, bundle / 'generator') == value, 'source altered')
        # The installed driver forwards clang diagnostics even on a successful
        # link. Verify the translation unit itself without silencing warnings.
        (independent / 'client.c').write_bytes(value)
        run(independent, args.cc, '-std=c11', '-Werror=parentheses-equality',
            '-fsyntax-only', '-I', bundle / 'sdk/include', 'client.c')
        print('matching check, IR, emission and direct generator', len(value), item['c_sha256'], flush=True)
        verify_boundaries(driver, args.cc, folder)
    print('four lengths, UTF-8, mismatches, NUL, incomplete and oversized lines verified')


if __name__ == '__main__':
    main()
