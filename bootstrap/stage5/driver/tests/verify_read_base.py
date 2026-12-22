"""Exercise application data lookup without the build tree or the original cwd."""
from pathlib import Path
import argparse
import shutil
import subprocess
import tempfile


SOURCE = Path(__file__).resolve().parents[4] / 'examples' / 'try_read.ku'


def execute(argv, work, expected=None):
    proc = subprocess.run(argv, stdin=subprocess.DEVNULL, cwd=work, capture_output=True, timeout=90)
    if proc.returncode or proc.stderr or (expected is not None and proc.stdout != expected):
        raise ValueError(f'{argv}: {proc.returncode} {proc.stdout[:130]!r} {proc.stderr[:240]!r}')


def exercise(root, compiler, bootstrap, relation):
    original = root / 'initial'
    source = original / '中文 "源"'
    output = source if relation == 'sibling' else original / 'out' / 'bin'
    if relation == 'ancestor':
        output = source / 'bin' / 'cli'
    output.mkdir(parents=True)
    source.mkdir(exist_ok=True)
    shutil.copyfile(SOURCE, source / 'example.ku')
    dest = output / 'example'
    flags = ['--root', original] if bootstrap else ['--release', '--offline']
    execute([compiler, 'build', source / 'example.ku', *flags, '-o', dest], original)
    moved = root / '新 目录'
    location = moved / dest.relative_to(original)
    path = moved / source.name / 'missing-config.ku'
    (source / 'example.ku').unlink()
    original.rename(moved)
    source.mkdir(parents=True)
    (source / path.name).write_text('obsolete', encoding='utf-8')
    (root / path.name).write_text('wrong cwd', encoding='utf-8')
    execute([location], root, b'using default config\n')
    path.write_text('新配置', encoding='utf-8')
    alias = root / 'alias'
    alias.symlink_to(location)
    for command in [location, alias]:
        execute([command], root, '新配置\n'.encode())
    path.unlink()
    execute([location], root, b'using default config\n')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('stage', type=Path)
    p.add_argument('--ku', required=True, type=Path)
    args = p.parse_args()
    for compiler, bootstrap in [(args.ku.resolve(), False), (args.stage.resolve() / 'bin/ku-stage5', True)]:
        for relation in ['nested', 'sibling', 'ancestor']:
            with tempfile.TemporaryDirectory() as tmp:
                exercise(Path(tmp).resolve(), compiler, bootstrap, relation)
                print(compiler.name, relation, 'relocation, missing file, symlink and decoy checks passed')


if __name__ == '__main__':
    main()
