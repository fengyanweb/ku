#!/usr/bin/env python3
"""Compare original and candidate graph scanners on byte-exact private snapshots."""
import argparse
from hashlib import sha256
from importlib.util import module_from_spec, spec_from_file_location
import json
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory


def load(tests, name):
    spec = spec_from_file_location(name, tests / (name + '.py'))
    module = module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def snapshot(folder):
    files = {}
    for path in folder.rglob('*'):
        if path.is_symlink():
            raise ValueError(f'linked input or output {path}')
        if path.is_file():
            files[path.relative_to(folder).as_posix()] = path.read_bytes()
    return files


def order(record, keys):
    if list(record) != keys:
        raise ValueError(f'changed wire fields {list(record)}')


def check_edit_bytes(record, source):
    # The end offset includes a comma when an argument follows, never the argument.
    pattern = rb'(__ku_interop_\w+)\("self",\s*"(\w+)"(?:,)?'
    expected = [dict(api=m[2].decode(), primitive=m[1].decode(), start=m.start(), end=m.end())
                for m in re.finditer(pattern, source)]
    if not expected or record['edits'] != expected:
        raise ValueError('incorrect UTF-8 byte offsets or intrinsic names')
    for edit in record['edits']:
        order(edit, ['api', 'end', 'primitive', 'start'])


def check_files(files, root, rust):
    record = json.loads(files['.ku-interop.json'])
    for op in record['ops']:
        order(op, ['api', 'borrow', 'buffer', 'release', 'target'])
        if not all(isinstance(v, str) for v in op.values()):
            raise ValueError('incorrect operation type')
    check_edit_bytes(record, (root / record['module']).read_bytes())
    if [value['api'] for value in record['ops']] != [value['api'] for value in record['edits']]:
        raise ValueError('incorrect operation order')
    if '.ku-interop-rust.json' in files:
        detail = json.loads(files['.ku-interop-rust.json'])
        order(detail, ['checksum', 'manifest', 'paths'])
        if (detail['manifest'] != 'rust/Cargo.toml'
                or detail['checksum'] != rust.digest(root / 'process')
                or record['files'] or record['module'] != 'process/src/bridge.ku'):
            raise ValueError('invalid Rust package metadata')
        prefix = root / 'process/src'
        paths = detail['paths']
        if len(paths) != len(set(paths)) or set(paths) != set(snapshot(prefix)):
            raise ValueError('incorrect package inputs')
    else:
        if record['module'] != 'src/host.ku' or record['files'] != ['host.c']:
            raise ValueError('incorrect C module binding')
        prefix = root / 'src'
        paths = ['host.h', 'host.c']
    for name in paths:
        if files['.ku-interop/' + name] != (prefix / name).read_bytes():
            raise ValueError(f'incorrectly staged source {name}')


def compare(before, after, project, rust, case, *, error=None, unused=False):
    original = snapshot(project)
    outputs = []
    for run, scanner in enumerate((before, after)):
        dest = project.parent / f'{case}-stage-{run}'
        dest.mkdir()
        entry = 'src/child.ku' if unused else 'src/main.ku'
        # Scanning never invokes a host compiler or package manager.
        res = subprocess.run([scanner, entry, '--stage-interop', dest], cwd=project,
                             env={'PATH': str(dest / 'absent')}, timeout=45,
                             stdin=subprocess.DEVNULL, capture_output=True)
        files = snapshot(dest)
        if snapshot(project) != original:
            raise ValueError(f'{case}: changed original')
        outputs.append((res.returncode, res.stdout, res.stderr, files))
        if error:
            if res.returncode != 1 or res.stdout or error not in res.stderr or any(dest.iterdir()):
                raise ValueError((case, scanner, error, res.returncode, res.stderr[:300], list(files)))
        elif res.returncode or res.stderr or not res.stdout:
            raise ValueError((case, scanner, res.returncode, res.stderr[:300]))
        elif unused:
            if files != {entry: original[entry]}:
                raise ValueError('unused package was staged')
        else:
            if (project / 'process').is_dir() != ('.ku-interop-rust.json' in files):
                raise ValueError(f'{case}: wrong metadata variant')
            check_files(files, project, rust)
    if outputs[0] != outputs[1]:
        raise ValueError(f'{case}: scanner changed stdout, stderr, status or file bytes')
    print(case, 'matched', {k: sha256(v).hexdigest() for k, v in outputs[1][3].items()
                            if k in ('.ku-interop.json', '.ku-interop-rust.json')}, flush=True)


def run(args, root):
    c = load(args.tests, 'verify_interop')
    rust = load(args.tests, 'verify_rust_local')
    rust.ROOT = args.devtools
    for scanner in (args.before, args.after):
        print(str(scanner), sha256(scanner.read_bytes()).hexdigest(), flush=True)
    if args.before.read_bytes() == args.after.read_bytes():
        raise ValueError('distinct scanner builds required')

    def check(name, *args_case, **kwargs):
        compare(args.before, args.after, root / name, rust, name, *args_case, **kwargs)

    for name, data in [('nullary', c.BASE), ('full', c.ABI)]:
        c.prepare(root / name, data)
        check(name)
    # Preserve the operation's exact UTF-8 byte span even after non-ASCII input,
    # CRLF and a generated helper name collision.
    host = '// 调用 🧪\r\nfn ku_boot_c_Value() {}\r\n' + c.BASE['host.ku'].replace('\n', '\r\n')
    c.prepare(root / 'collision', dict(c.BASE, **{'host.ku': host}))
    check('collision')
    for name, data, file, old, new, expected in [
            ('unknown', c.BASE, 'host.ku', '"Value"', '"Absent"', b'undeclared local C export'),
            ('empty', c.ABI, 'host.ku', '"Small",n)', '"Small",)', b'empty C operation argument'),
            ('private', c.BASE, 'ku.interop', 'export.Value', 'export.value', b'public C binding'),
            ('borrow', c.ABI, 'ku.interop', 'borrow.Echo = "cstr"', 'borrow.Echo = "str"', b'cstr borrow'),
    ]:
        if data[file].count(old) != 1:
            raise ValueError(f'changed fixture {name}')
        c.prepare(root / name, {**data, file: data[file].replace(old, new)})
        check(name, error=expected)
    for name in ('rust', 'unused', 'stale', 'invalid'):
        project = root / name
        rust.copy_project(project)
        error = None
        if name == 'stale':
            (project / 'process/src/rust/src/lib.rs').write_bytes(b'// changed\n')
            error = b'ku.lock does not match'
        if name == 'invalid':
            before = rust.digest(project / 'process')
            bindings = project / 'process/src/bindings.interop'
            value = bindings.read_bytes()
            if b'owned_cstr:devtools_release' not in value:
                raise ValueError('changed Rust fixture')
            bindings.write_bytes(value.replace(b'owned_cstr:devtools_release', b'wrong'))
            after = rust.digest(project / 'process')
            lock = project / 'ku.lock'
            if lock.read_bytes().count(before.encode()) != 2:
                raise ValueError('unexpected Rust lock')
            lock.write_bytes(lock.read_bytes().replace(before.encode(), after.encode()))
            error = b'unrecognized native return directive'
        check(name, error=error, unused=name == 'unused')


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--before', required=True, type=Path)
    cli.add_argument('--after', required=True, type=Path)
    cli.add_argument('--tests', type=Path, default=Path(__file__).resolve().parent)
    cli.add_argument('--devtools', type=Path, default=Path(__file__).resolve().parents[4] / 'apps/devtools')
    options = cli.parse_args()
    for attr in vars(options):
        setattr(options, attr, getattr(options, attr).resolve(strict=True))
    with TemporaryDirectory(prefix="ku-graph-records-") as temp:
        run(options, Path(temp).resolve())
