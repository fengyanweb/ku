"""Construct only the project scanner, using its private native package reader."""
from hashlib import sha256
from pathlib import Path
import os
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
MODULE = Path('bootstrap/stage5')
ADAPTER = MODULE / 'packages/tree_stream.ku'
EXTRAS = ('graph-mod.in', 'graph-lock.in', 'graph-interop.in',
          'tree_stream.c', 'tree_stream.h', 'graph_bridge.py',
          'verify_tree_stream.c', 'verify_tree_stream.py', 'packages/verify.py')


def checked(path):
    if not path.is_file() or path.resolve(strict=True) != path:
        raise ValueError(f'expected a regular scanner file: {path}')
    return path.read_bytes()


def checksum(path):
    return sha256(checked(path)).hexdigest()


def inputs(directory):
    return {p.relative_to(directory).as_posix(): checksum(p)
            for p in sorted(directory.rglob('*')) if p.is_file()}


def write_project(project, copy_graph):
    project.mkdir()
    src = project / 'src'
    copy_graph(src)
    # A project's C interop adapter is a direct child of its source root.
    # Relocate only that import; the repository keeps all scanner sources
    # below bootstrap/stage5. The build receipt captures the actual closure.
    adapter = src / ADAPTER
    target = src / ADAPTER.name
    if os.path.lexists(target):
        raise ValueError('scanner adapter collision')
    adapter.rename(target)
    tree = src / MODULE / 'packages/tree.ku'
    rel = b'import { TreeHash, TreeStage } from "./tree_stream.ku"\n'
    raw = checked(tree)
    if not raw.startswith(rel) or raw.count(rel) != 1:
        raise ValueError('scanner adapter import changed')
    tree.write_bytes(rel.replace(b'"./', b'"../../../') + raw[len(rel):])
    for role in ('mod', 'lock', 'interop'):
        part = src if role == 'interop' else project
        (part / ('ku.' + role)).write_bytes(checked(HERE / f'graph-{role}.in'))
    for name in ('tree_stream.h', 'tree_stream.c', 'host.h', 'sha256.c'):
        folder = HERE / 'driver/src' if name in ('host.h', 'sha256.c') else HERE
        (src / name).write_bytes(checked(folder / name))


def companion_digest(bridge, filename):
    # Same framed tree hash as src/cli/interop_binding.rs for the one
    # companion leaf. The identity file itself is not included.
    name = filename.encode('ascii')
    data = checked(bridge / filename)
    digest = sha256()
    for block in (name, data):
        digest.update(len(block).to_bytes(8, 'little'))
        digest.update(block)
    return digest.hexdigest()


def scanner_runtime(directory):
    interop = directory / 'ku-runtime.d/interop'
    bridges = [p for p in interop.iterdir() if p.is_dir()]
    if len(bridges) != 1:
        raise ValueError('expected one private scanner bridge')
    bridge = bridges[0]
    key = bridge.name
    if len(key) != 64 or any(c not in '0123456789abcdef' for c in key):
        raise ValueError('expected scanner bridge identity')
    metadata = checked(bridge / '.ku-bridge-identity').decode('ascii').splitlines()
    if (len(metadata) != 2 or metadata[0] not in ('libku_bridge.dylib', 'libku_bridge.so')
            or metadata[1] != companion_digest(bridge, metadata[0])):
        raise ValueError('unexpected scanner bridge bytes')
    identity = inputs(directory / 'ku-runtime.d')
    expected = {'interop/' + key + '/' + name for name in (metadata[0], '.ku-bridge-identity')}
    lock = interop / (key + '.lock')
    if lock.exists():
        if checked(lock):
            raise ValueError('expected an empty compiler artifact lock')
        expected.add('interop/' + key + '.lock')
    if set(identity) != expected:
        raise ValueError('unexpected companion in isolated scanner output')
    return key, identity


def build(ku, binary, copy_graph, *, capture=None):
    # install.py only calls this inside a fresh, unpublished output tree.
    if os.path.lexists(binary):
        raise ValueError(f'refusing to replace existing scanner: {binary}')
    with tempfile.TemporaryDirectory(prefix='ku-graph-') as folder:
        tmp = Path(folder).resolve()
        root = tmp / 'project'
        write_project(root, copy_graph)
        staged = inputs(root)
        out = tmp / 'bin'
        out.mkdir()
        scanner = out / 'ku-graph'
        subprocess.run([ku, 'i', '--locked'], check=True, cwd=root, timeout=60)
        subprocess.run([ku, 'build', '--offline', '--release', '-o', scanner],
                       check=True, cwd=root, timeout=120)
        # Stage 0 may add file records to its private ku.lock.
        for name, digest in staged.items():
            if name != 'ku.lock' and checksum(root / name) != digest:
                raise ValueError(f'scanner source changed during build: {name}')
        entry = MODULE / 'graph.ku'
        closure = subprocess.check_output([scanner, entry], cwd=root / 'src', timeout=30)
        expected = checked(HERE / 'graph.sources').splitlines()
        expected = [b'tree_stream.ku' if path == ADAPTER.as_posix().encode() else path
                    for path in expected]
        if closure != b'\n'.join(expected) + b'\n':
            raise ValueError('project scanner closure differs from graph.sources')
        generated = list((root / '.ku/build/release/c').glob('*/*.c'))
        if len(generated) != 1:
            raise ValueError('expected one generated C scanner translation unit')
        if capture is not None:
            with Path(capture).open('xb') as fp:
                fp.write(checked(generated[0]))
        key, files = scanner_runtime(out)
        # Preserve every existing launcher artifact. Carry just the new
        # content-addressed runtime alongside ku-graph; no compiler cache.
        runtime = binary.parent / 'ku-runtime.d'
        prior = inputs(runtime)
        if set(files) & set(prior):
            raise ValueError('scanner and launcher runtime collision')
        sibling = runtime / 'interop'
        sibling.mkdir(exist_ok=True, parents=True)
        if sibling.resolve() != sibling:
            raise ValueError('unexpected link in runtime destination')
        for child in (key, key + '.lock'):
            target = sibling / child
            if os.path.lexists(target):
                raise ValueError(f'existing bridge destination: {child}')
        source = out / 'ku-runtime.d/interop'
        shutil.copytree(source / key, sibling / key)
        lock = key + '.lock'
        if (source / lock).is_file():
            shutil.copyfile(source / lock, sibling / lock)
        if inputs(runtime) != {**prior, **files}:
            raise ValueError('scanner publication changed launcher artifacts')
        shutil.copy2(scanner, binary)
        if checksum(binary) != checksum(scanner):
            raise ValueError('scanner changed on copy')
        return {'inputs': staged, 'closure_sha256': sha256(closure).hexdigest(),
                'c_sha256': checksum(generated[0]), 'runtime': files,
                'adapter': key, 'binary_sha256': checksum(binary)}
