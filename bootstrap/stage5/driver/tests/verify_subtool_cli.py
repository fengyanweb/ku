"""Build the unmodified subtitle project with Stage 5 and replay the installed CLI."""
import argparse
from hashlib import sha256
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


SAMPLE = 'samples/采访 中文.srt'
SECOND = 'samples/translation.srt'
COMMANDS = (
    (('check', SAMPLE), ()),
    (('shift', SAMPLE, '--time', '-1500', '-o', 'early.srt'), ('early.srt',)),
    (('convert', 'early.srt', '--to', 'vtt', '-o', 'early.vtt'), ('early.vtt',)),
    (('split', SAMPLE, '--at', '00:01:00.000', '--out-dir', 'parts'),
     ('parts/left.srt', 'parts/right.srt')),
    (('merge', 'parts/left.srt', 'parts/right.srt', '--offset', '60000', '-o', 'full.srt'),
     ('full.srt',)),
    (('bilingual', SAMPLE, SECOND, '-o', 'bilingual.srt'), ('bilingual.srt',)),
    (('extract', 'bilingual.srt', '-o', 'text.txt'), ('text.txt',)),
    (('batch', 'convert', 'samples', '--to', 'vtt', '--out-dir', 'output-dir'),
     ('output-dir/translation.vtt', 'output-dir/采访 中文.vtt')),
)
OVERWRITE = ('shift', SAMPLE, '--time', '1000', '-o', 'early.srt')


def digest(path):
    result = sha256()
    with path.open('rb') as stream:
        for block in iter(lambda: stream.read(65536), b''):
            result.update(block)
    return result.hexdigest()


def files(directory):
    result = {}
    for item in directory.rglob('*'):
        if item.is_symlink() or not (item.is_file() or item.is_dir()):
            raise AssertionError(f'unexpected file type: {item}')
        if item.is_file():
            result[item.relative_to(directory).as_posix()] = item.read_bytes()
    return result


def invoke(cwd, env, command, timeout=10):
    process = subprocess.run(command, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                             capture_output=True, timeout=timeout)
    return process.returncode, process.stdout, process.stderr


def build(work, stage, project, env):
    # Keep the local core package, lockfile and application sources together.
    # Discard the entire build tree before running either relocated executable.
    with tempfile.TemporaryDirectory(dir=work, prefix='构建 ') as tmp:
        tree = Path(tmp) / 'project'
        shutil.copytree(project, tree, symlinks=True, ignore=shutil.ignore_patterns('.git', '.ku'))
        original = files(tree)
        shutil.copytree(tree / 'samples', work / 'fixtures')
        for name, entry in (('subtool', 'src/main.ku'),
                            ('subtitles-test', 'src/tests/subtitles_test.ku')):
            exe = Path(tmp) / name
            status, out, err = invoke(
                tree, env, [stage / 'bin/ku-stage5', 'build', entry, '--root', '.', '-o', exe], 90)
            if status or err or not exe.is_file() or exe.is_symlink():
                raise AssertionError((entry, status, out[:256], err[:1024]))
            identity = digest(exe)
            moved = work / name
            shutil.move(exe, moved)
            if digest(moved) != identity:
                raise AssertionError(f'{entry}: executable changed during relocation')
            print('built', entry, identity, flush=True)
        for path, content in original.items():
            if (tree / path).read_bytes() != content:
                raise AssertionError(f'build modified project file {path}')


def check_content(outputs):
    if outputs['early.srt'] != (
            '1\n00:00:00,000 --> 00:00:01,500\n你好，Ku！\nHello, Ku!\n\n'
            '2\n00:00:58,400 --> 00:01:00,000\n下一分钟\n\n').encode():
        raise AssertionError('shift did not drop and clip correctly')
    if not outputs['early.vtt'].startswith(b'WEBVTT\n\n00:00:00.000 --> 00:00:01.500\n'):
        raise AssertionError('incorrect VTT header or first cue')
    left = outputs['parts/left.srt']
    if (not left.endswith('00:00:59,900 --> 00:01:00,000\n下一分钟\n\n'.encode())
            or outputs['parts/right.srt'] != '1\n00:00:00,000 --> 00:00:01,500\n下一分钟\n\n'.encode()
            or outputs['full.srt'] != left + '4\n00:01:00,000 --> 00:01:01,500\n下一分钟\n\n'.encode()):
        raise AssertionError('split/merge boundary changed')
    if outputs['text.txt'] != '开场\nOpening\n你好，Ku！\nHello, Ku!\nBonjour Ku !\n下一分钟\nNext minute\n'.encode():
        raise AssertionError('bilingual extraction changed')
    for name in ('translation', '采访 中文'):
        data = outputs[f'output-dir/{name}.vtt']
        if not data.startswith(b'WEBVTT\n\n') or data.count(b'-->') != 3:
            raise AssertionError(f'invalid batch output: {name}')


def replay(work, program, env):
    # Both runs have the exact same cwd. Do not rewrite the absolute paths
    # printed by batch, including the Unicode and space in the directory name.
    cwd = work / '字幕 回归'
    cwd.mkdir()
    shutil.copytree(work / 'fixtures', cwd / 'samples')
    before = files(cwd)
    observations = []
    for args, created in COMMANDS:
        status, out, err = invoke(cwd, env, [program, *args])
        if status or err:
            raise AssertionError((program.name, args, status, out[:256], err[:512]))
        expected = {'check': b'SRT: 3 cues\n', 'shift': b'removed: 1\n',
                    'batch': ''.join(f'OK {cwd}/{path}\n' for path in created).encode()}
        if args[0] in expected and out != expected[args[0]]:
            raise AssertionError((args, out, expected[args[0]]))
        after = files(cwd)
        if set(after) != set(before).union(created) or any(after[k] != v for k, v in before.items()):
            raise AssertionError((args, 'unexpected file changes', sorted(after)))
        observations.append((status, out, err, after))
        before = after
    check_content(before)
    status, out, err = invoke(cwd, env, [program, *OVERWRITE])
    after = files(cwd)
    if status != 1 or not err or before != after:
        raise AssertionError(('refuse overwrite', status, out[:256], err[:512]))
    observations.append((status, out, err, after))
    return observations


def check(work, stage, sources, reference):
    # Restrict PATH to native build tools. The reference is only a previously
    # installed application, never a compiler or a source of generated C.
    tools = work / 'tools'
    tools.mkdir()
    for tool in ('cc', 'gcc', 'clang', 'as', 'ld', 'ar', 'ranlib', 'xcrun', 'dsymutil'):
        path = shutil.which(tool)
        if path:
            (tools / tool).symlink_to(Path(path).absolute())
    env = {k: v for k, v in os.environ.items() if not k.startswith(('KU_', 'RUST', 'CARGO'))}
    env.update(PATH=str(tools), TMPDIR=str(work))
    build(work, stage, sources / 'apps/subtool', env)
    empty = work / '测试'
    empty.mkdir()
    result = invoke(empty, env, [work / 'subtitles-test'])
    if result != (0, b'', b'') or files(empty):
        raise AssertionError(('subtitles_test.ku', result))
    print('passed src/tests/subtitles_test.ku', flush=True)
    copied = work / 'reference'
    shutil.copy2(reference, copied)
    if digest(copied) != digest(reference):
        raise AssertionError('reference copy differs from installed CLI')
    expected = replay(work, copied, env)
    (work / '字幕 回归').rename(work / 'reference-results')
    actual = replay(work, work / 'subtool', env)
    for index, (ref, got) in enumerate(zip(expected, actual)):
        label = COMMANDS[index][0][0] if index < len(COMMANDS) else 'refuse overwrite'
        if ref != got:
            changed = [k for k in sorted(ref[3].keys() | got[3].keys())
                       if ref[3].get(k) != got[3].get(k)]
            raise AssertionError((label, ref[:3], got[:3], changed))
        print('matched', label, flush=True)
    if len(expected) != len(actual) or len(actual) != len(COMMANDS) + 1:
        raise AssertionError('incomplete CLI transcript')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--sources', type=Path, default=Path(__file__).resolve().parents[4])
    parser.add_argument('--reference', type=Path, required=True)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='ku-subtool-') as directory:
        check(Path(directory).resolve(), options.stage.resolve(),
              options.sources.resolve(), options.reference.resolve())
