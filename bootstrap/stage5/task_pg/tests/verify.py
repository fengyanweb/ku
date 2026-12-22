"""Use an existing ABI oracle only as a header for isolated runtime tests."""
import argparse
import hashlib
import subprocess
import tempfile
from pathlib import Path

from negative import cases

TESTS = Path(__file__).resolve().parent


def require(test, why):
    if not test:
        raise ValueError(why)


def run(root, *args, reject=None):
    result = subprocess.run(args, cwd=root, capture_output=True, stdin=subprocess.DEVNULL, timeout=180)
    if reject is not None:
        require(result.returncode > 0 and not result.stdout and reject.encode() in result.stderr,
                (reject, result.returncode, result.stderr[:500]))
    else:
        require(not result.returncode and not result.stderr, (args, result.returncode, result.stderr[:900]))
    return result.stdout


def main():
    args = argparse.ArgumentParser()
    for name in ('flow', 'generator', 'example', 'clang', 'libpq', 'abi'):
        args.add_argument('--' + name, type=lambda x: Path(x).resolve(strict=True), required=True)
    args.add_argument('--get-generator', type=lambda x: Path(x).resolve(strict=True))
    config = args.parse_args()
    source = config.example.read_bytes()
    require(hashlib.sha256(source).hexdigest() ==
            '852b427de933e872fdf0dea88aefd31d584e8317bab0b8ee9f222035cd16fb24', 'different example')
    require(config.abi.name == 'pg.c.c' and hashlib.sha256(config.abi.read_bytes()).hexdigest() ==
            'c1b831ae4f0feada867bd41bfe561c202e67e62baabe57e57ea0c0a88f719d05', 'different test ABI')
    with tempfile.TemporaryDirectory(prefix='ku-stage5-pg-') as folder:
        root = Path(folder)

        def emit(data, reject=None):
            (root / 'mode').write_bytes(b'declared')
            (root / 'module.ku').write_bytes(data)
            ir = run(root, config.flow)
            (root / 'declared.ir').write_bytes(ir)
            return run(root, config.generator, reject=reject)

        code = emit(source)
        require(hashlib.sha256((root / 'declared.ir').read_bytes()).hexdigest() ==
                '572cb8e2ac115c3474fba65cf7ed876a3ca5af41abdbe4acc765e905e22a2528', 'different tree')
        for old, new, reason in cases:
            changed = source.replace(old.encode(), new.encode(), 1)
            require(changed != source, old)
            emit(changed, reason)
        require(code == emit(source), 'post-error generation changed')
        def compile_run(code, test):
            (root / 'generated.inc').write_bytes(code)
            (root / 'test.c').write_bytes(test)
            run(root, config.clang, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                '-pthread', '-pedantic-errors', '-include', TESTS / 'private.h',
                '-isystem', config.abi.parent, '-fsanitize=address,undefined',
                '-fsanitize-address-outline-instrumentation',
                '-fno-sanitize-recover=all', '-fno-omit-frame-pointer', 'test.c', config.libpq,
                '-lm', '-o', 'check')
            require(not run(root, root / 'check'), 'unexpected output')

        compile_run(code, (TESTS / 'block.c').read_bytes())
        if config.get_generator:
            import get_cases
            config.generator = config.get_generator
            get_cases.check(root, source, code, emit, compile_run)
    print('pass', len(cases), 'rejected variants and nine row/branch outcomes')


if __name__ == '__main__':
    main()
