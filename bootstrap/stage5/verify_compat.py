#!/usr/bin/env python3
"""Measure subset coverage against exact Ku fixtures. Never fall back to another backend."""
from __future__ import annotations

import argparse
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]


def corpus():
    for name, count in [('boundaries', 33), ('combinations', 120)]:
        rows = local(ROOT, f'tests/fixtures/dev02/{name}.tsv').read_text(encoding='utf-8').splitlines()
        if len(rows) != count:
            raise ValueError(f'case count changed in {name}')
        for line in rows:
            label, value, source = line.split('\t', 2)
            yield name + '/' + label, source.encode(), (value.replace('\\n', '\n') + '\n').encode()
    for name, answer in [('escaping', b'19\n'), ('float', b'3\n'), ('rows', b'2\n')]:
        yield name, local(ROOT, f'tests/fixtures/dev03/{name}_boundary.ku').read_bytes(), answer


def invoke(argv, cwd, stdin=b''):
    try:
        proc = subprocess.run(argv, input=stdin, capture_output=True, timeout=90, cwd=cwd)
        return proc.returncode, proc.stdout, proc.stderr
    except subprocess.TimeoutExpired:
        return 124, b'', b'timed out'


def result(row, phase, status, message):
    row[phase] = status
    if status or message:
        row['failure'] = phase
        row['diagnostic'] = message.decode('utf-8', 'replace').strip()[:750]
        return False
    return True


def declares_library(project):
    path = project / 'ku.mod'
    return not path.is_symlink() and path.is_file() and re.search(
        rb'(?m)^[ \t]*type[ \t]*=[ \t]*"lib"[ \t]*(?:#[^\n]*)?\r?$', path.read_bytes()
    ) is not None


def has_main(flow):
    nodes = [json.loads(line) for line in flow.splitlines()]
    if not nodes or nodes[-1]['kind'] != 'Program':
        raise ValueError('missing program in ku-flow output')
    top = set(nodes[-1]['args'])
    return any(node['id'] in top and node['kind'] in ('Function', 'AsyncFunction')
               and node['text'] == 'main' for node in nodes)


def local(root, name):
    path = root
    for part in name.split('/'):
        if part in ('', '.', '..') or '\\' in part or ':' in part:
            raise ValueError(f'nonlocal input {name!r}')
        path = path / part
        if path.is_symlink():
            raise ValueError(f'linked input {name!r}')
    return path


def inputs_for(project, files, label):
    # Called only after ku-graph has validated the original lock and tree.
    # Include all digest-bearing files, not just imported dependency modules.
    names = set(files)
    for name in ('ku.mod', 'ku.lock'):
        if local(project, name).is_file():
            names.add(name)
    if 'ku.lock' in names and 'ku.mod' not in names:
        raise ValueError('unexpected lock without a project manifest')
    if 'ku.lock' in names:
        lock = (project / 'ku.lock').read_text(encoding='utf-8')
        for folder in re.findall(r'^source = "path:([^"]+)"$', lock, re.M):
            package = local(project, folder)
            for name in ('ku.mod', 'src', 'LICENSE', 'LICENSE.md', 'LICENSE.txt',
                         'NOTICE', 'NOTICE.md', 'NOTICE.txt', 'COPYING'):
                path = local(package, name)
                if path.is_file():
                    names.add(path.relative_to(project).as_posix())
                elif path.is_dir():
                    for child in path.rglob('*'):
                        if child.is_symlink():
                            raise ValueError('linked dependency entry')
                        if child.is_file():
                            names.add(child.relative_to(project).as_posix())
        for file in re.findall(r'^path = "([^"@][^"]*)"$', lock, re.M):
            names.add(file)
    if label == 'apps/subtool/src/main.ku':
        names.add('samples/采访 中文.srt')
    return {name: local(project, name).read_bytes() for name in sorted(names)}


def hashes(files):
    return {name: sha256(data).hexdigest() for name, data in files.items()}


def materialize(root, files):
    root.mkdir()
    for name, data in files.items():
        path = local(root, name)
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open('xb') as stream:
            stream.write(data)


def write_oracle(label, entry, *decoys):
    if label != 'src/cli.rs#template-fs':
        return None
    files = {entry / 'hello.txt': b'Hello Ku'}
    for index, directory in enumerate(decoys):
        files[directory / 'hello.txt'] = f'decoy-{index}'.encode()
    for path, data in files.items():
        with path.open('xb') as stream:
            stream.write(b'longer stale content' if path.parent == entry else data)
    return lambda: all(not path.is_symlink() and path.is_file() and path.read_bytes() == data
                       for path, data in files.items())


def measure(bin_dir, project, src, label, dest, expected, data=b'', *, argv=(), snapshot=False):
    driver = bin_dir / 'ku-stage5'
    graph = bin_dir / 'ku-graph'
    output = dest / 'generated'
    program = dest / 'app'
    row = {'case': label, 'sha256': sha256(local(project, src).read_bytes()).hexdigest()}
    if argv:
        row['argv'] = list(argv)
    if data:
        row['stdin'] = data.decode()
    if expected is not None:
        row['expected_stdout'] = expected.decode()
    for name in ('ku.mod', 'ku.lock'):
        path = project / name
        if not path.is_symlink() and path.is_file():
            row[name] = sha256(path.read_bytes()).hexdigest()
    # This file is a template for an externally prepared consumer. Never
    # download its vendor sources, install bindings or access a database here.
    if label == 'examples/interop-native/main.ku' and not {'ku.mod', 'ku.lock'} <= row.keys():
        row['failure'] = 'dependency_preparation'
        row['diagnostic'] = 'Offline example requires a prepared SQLite and TinyXML-2 project with a lock'
        return row
    staging = dest / 'sources'
    staging.mkdir()
    rc, manifest, err = invoke([graph, src, '--stage-interop', staging], project)
    if not result(row, 'graph', rc, err):
        return row
    files = manifest.decode().splitlines()
    row['modules'] = {f: sha256(local(staging, f).read_bytes()).hexdigest() for f in files}
    originals = inputs_for(project, files, label)
    row['inputs'] = hashes(originals)
    if snapshot:
        project = dest / 'project'
        materialize(project, originals)
    if label == 'examples/try_read.ku#present':
        (dest / 'missing-config.ku').write_text('not the source', encoding='utf-8')
        (project / 'missing-config.ku').write_text('已读', encoding='utf-8')
    inspect = dest / 'inspect'
    inspect.mkdir()
    alternative = None
    library = False
    for f in files:
        shutil.copyfile(staging / f, inspect / 'module.ku')
        # Record the pre-specialization syntax and the post-specialization
        # plan independently. A layout rejection is not a grammar failure.
        for mode, phase in [(b'declared', 'parse'), (b'linked', 'lower')]:
            (inspect / 'mode').write_bytes(mode)
            rc, flow, err = invoke([bin_dir / 'ku-flow'], inspect)
            if phase == 'parse' and rc == 0 and not err:
                declared = flow
            if phase == 'lower' and rc == 1 and len(files) == 1 and has_main(declared):
                # Keep the linked-layout rejection. An independent typed
                # lowering must account for the entire original tree below.
                alternative = [json.loads(line) for line in declared.splitlines()]
                row['linked_layout'] = {'rc': rc, 'diagnostic': err.decode('utf8', 'replace')[:750]}
                break
            if not result(row, phase, rc, err):
                row['module'] = f
                return row
            row.setdefault(phase + '_sha256', {})[f] = sha256(flow).hexdigest()
        if f == src and declares_library(project) and not has_main(flow):
            library = True
    if library:
        # The ordinary launcher checks the reachable main closure. Only
        # report project binding for a library, without fabricating a main.
        row['entry_kind'] = 'library_without_main'
        (staging / 'modules.txt').write_bytes(manifest)
        rc, _, err = invoke([bin_dir / 'ku-bootstrap', 'check-project', 'modules.txt'], staging)
        result(row, 'library_bind', rc, err)
        return row
    rc, _, err = invoke([driver, 'check', src, '--root', project], project)
    if not result(row, 'bind_and_check_reachable', rc, err):
        return row
    rc, ir, err = invoke([driver, 'ir', src, '--root', project], project)
    if not result(row, 'emit_ir', rc, err):
        return row
    rc, _, err = invoke([driver, 'emit-c', src, '--root', project, '-o', output], project)
    if not result(row, 'emit', rc, err):
        return row
    plan = json.loads((output / 'link-plan.json').read_bytes())
    if json.loads(ir) != plan or set(plan['operations']) != set(files):
        result(row, 'ir_mismatch', 1, b'IR differs between inspection and C emission')
        return row
    if alternative is not None:
        modes = {p['unit'].get('mode') for p in plan['providers']}
        matched = [key for mode, key in [('products', 'product_types'), ('integer-object', 'object_types'), ('text-object', 'object_types'), ('mixed-object', 'object_types'), ('string-array-json', 'string_array_types')]
                   if mode in modes and plan.get(key)]
        if len(matched) != 1 or plan['operations'][src] != alternative:
            result(row, 'lower', 1, b'unverified replacement for linked layout')
            return row
        row['alternative'] = matched[0]
        row['lower'] = 0
        row['lower_sha256'] = {src: sha256(json.dumps(plan[matched[0]], sort_keys=True).encode()).hexdigest()}
    row['ir'] = sha256(json.dumps(plan, sort_keys=True).encode()).hexdigest()
    row['units'] = [p['c_sha256'] for p in plan['providers']]
    rc, _, err = invoke([driver, 'build', src, '--root', project, '-o', program], project)
    if not result(row, 'link', rc, err):
        return row
    row['binary'] = sha256(program.read_bytes()).hexdigest()
    if expected is not None:
        effects = write_oracle(label, (project / src).parent, dest)
        rc, stdout, err = invoke([program, *argv], dest, data)
        row['stdout'] = stdout.decode('utf-8', 'replace')
        if result(row, 'exec', rc, err):
            row['match'] = stdout.replace(b'\r\n', b'\n') == expected
            if not row['match']:
                row['failure'] = 'stdout'
            elif effects is not None:
                row['file_effects'] = row['match'] = effects()
                if not row['match']:
                    row['failure'] = 'filesystem'
    return row


def embedded(file, start, end, *, begins=''):
    # Only read the original Ku literals. Do not invoke the host language.
    text = local(ROOT, file).read_text(encoding='utf-8')
    if text.count(start + begins) != 1:
        raise ValueError(f'fixture delimiters changed in {file}')
    body = text[text.index(start + begins) + len(start):]
    if end not in body:
        raise ValueError(f'unterminated fixture in {file}')
    return body.split(end, 1)[0].encode()


def examples(nonce=None):
    # A separate allowlist controls execution. A successful link of a
    # service or database example never triggers startup.
    cases = {
        'hello': b'Hello Ku\n',
        'terminal_input': '请输入名字：你好，Ku！\n'.encode(),
        'closure': b'Bye Ku\n1\n2\n',
        'json': '{"absent":null,"active":true,"count":7,"embedded_nul":"left\\u0000right","escaped":"引号\\"反斜杠\\\\换行\\n","name":"中文😀","nested":{"numbers":[[1,2],[3]]},"ratio":1.5}\nroundtrip ok\njson/parse_error\nexpected json value at byte 7\n'.encode(),
        'json_typed': '{"counter":8,"data":{"items":[1,true,null],"text":"中文🙂"},"id":"example"}'.encode() + b'\n',
        'try_read': b'using default config\n',
        'http_server': None, 'native_task_structured_http': None,
        'http_pg_async': None, 'interop-native/main': None,
        'arrays': b'1\n3\nLang\n', 'control_flow': b'sum ok\n3\n4\n',
        'fib': b'55\n', 'function': b'30\n', 'imports': b'10\n5\n',
        'import_all': b'3\n8\n', 'match': b'42\n',
        'result': b'cleanup\ncaught: name missing\n', 'structs': b'Ident:name\n',
    }
    for name, answer in cases.items():
        source = ROOT / 'examples' / (name + '.ku')
        label = source.relative_to(ROOT).as_posix()
        yield label, source.parent, source.name, answer, (), b'Ku\n' if name == 'terminal_input' else b''
    yield 'examples/try_read.ku#present', ROOT / 'examples', 'try_read.ku', '已读\n'.encode(), (), b''

    # Preserve empty arguments, whitespace, UTF-8, literal switches and
    # quoting. Store the actual vector in every affected row for replay.
    if nonce is None:
        nonce = secrets.token_hex(6)
    if not re.fullmatch('[0-9a-f]{12}', nonce):
        raise ValueError('invalid CLI fixture nonce')
    args = ('本地 示例😀 ' + nonce, '', 'a b', '--', '--help', '-1500',
            'x\ny', 'C:\\with space\\literal"quote')
    encoded = (json.dumps(args, ensure_ascii=False, separators=(',', ':')) + '\n').encode()
    for app, src, answer, argv in [
        ('devtools', 'src/child.ku', encoded, args),
        ('devtools', 'src/main.ku', None, ()),
        ('subtool', 'src/main.ku', b'SRT: 3 cues\n', ('check', 'project/samples/采访 中文.srt')),
        ('subtool', 'src/server.ku', None, ()),
        ('subtool', 'src/tests/subtitles_test.ku', b'', ()),
        ('subtool/core', 'src/api.ku', None, ()),
        ('kit', 'src/number.ku', None, ()),
    ]:
        project = ROOT / 'apps' / app
        yield (project / src).relative_to(ROOT).as_posix(), project, src, answer, argv, b''

    # Exercise the actual built-in source templates and existing fixtures
    # as separate source graphs. These are not initialized/installed projects.
    for template, answer, argv in [('fs', b'Hello Ku\n', ()),
                                   ('cli', ('\n'.join(args) + '\n').encode(), args)]:
        text = embedded('src/cli.rs', f'"{template}" => {{\n            r#"', '"#')
        yield f'src/cli.rs#template-{template}', {'main.ku': text}, 'main.ku', answer, argv, b''
    file = 'bootstrap/stage5/driver/tests/verify_cli_args.py'
    parts = {name: embedded(file, var + ".write_text('''", "'''")
             for name, var in [('main.ku', 'source'), ('helper.ku', 'helper')]}
    answer = f'{len(args)}\n{len(args)}\n{args[0]}\n'.encode()
    yield file + '#repeated', parts, 'main.ku', answer, args, b''
    file = 'tests/generic_import_test.rs'
    parts = {'library.ku': embedded(file, 'const LIBRARY: &str = r#"', '"#;'),
             'main.ku': embedded(file, 'let source = r#"', '"#;', begins='import lib from')}
    yield file + '#namespace', parts, 'main.ku', b'7\nowned\nowned\nowned\n9\n', (), b''


def exercise_child(directory, project, dest, row):
    """Run the real locked devtools project against its sibling executable."""
    child = dest / '子 进程'
    source = local(project, 'src/child.ku')
    row['child_source'] = sha256(source.read_bytes()).hexdigest()
    rc, _, err = invoke([directory / 'ku-stage5', 'build', 'src/child.ku',
                         '--root', project, '-o', child], project)
    if not result(row, 'link_child', rc, err):
        return
    row['child_binary'] = sha256(child.read_bytes()).hexdigest()
    text = '开发版 "参数" ' + secrets.token_hex(8)
    encoded = json.dumps([text, '', 'a b', '--'], ensure_ascii=False, separators=(',', ':'))
    expected = ('exit=0\nstdout=' + encoded + '\n\nstderr=\n').encode()
    row['child_text'] = text
    row['child_expected'] = expected.decode()
    try:
        p = subprocess.run([dest / 'app'], cwd=dest, input=b'', timeout=90,
                           env={'KU_DEV_CHILD': str(child), 'KU_DEV_TEXT': text},
                           capture_output=True)
    except subprocess.TimeoutExpired:
        result(row, 'exec', 124, b'timed out')
        return
    row['stdout'] = p.stdout.decode('utf-8', 'replace')
    if result(row, 'exec', p.returncode, p.stderr):
        row['match'] = p.stdout == expected
        if not row['match']:
            row['failure'] = 'stdout'


def measure_example(directory, case, dest):
    label, project, src, expected, argv, data = case
    root = dest / 'project'
    if isinstance(project, dict):
        materialize(root, project)
        return measure(directory, root, src, label, dest, expected, data, argv=argv)
    local(ROOT, project.relative_to(ROOT).as_posix())
    row = measure(directory, project, src, label, dest, expected, data, argv=argv, snapshot=True)
    if label == 'apps/devtools/src/main.ku' and row.get('link') == 0 and 'failure' not in row:
        exercise_child(directory, project, dest, row)
    return row


def outcome(row):
    if 'failure' in row:
        return row['failure']
    if row.get('entry_kind') == 'library_without_main':
        return 'library_bound'
    return 'matched' if row.get('match') else 'linked'


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('stage5', type=Path)
    cli.add_argument('out', type=Path)
    args = cli.parse_args()
    directory = args.stage5.resolve() / 'bin'
    records = []
    args.out.mkdir()
    tools = {name: sha256((directory / name).read_bytes()).hexdigest()
             for name in ('ku-flow', 'ku-stage5', 'ku-bootstrap', 'ku-graph')}
    with (args.out / 'results.jsonl').open('x', encoding='utf-8') as stream:
        def save(row):
            records.append(row)
            print(json.dumps(row, ensure_ascii=False), file=stream, flush=True)

        for label, source, expected in corpus():
            with tempfile.TemporaryDirectory() as tmp:
                dest = Path(tmp).resolve()
                root = dest / 'project'
                root.mkdir()
                (root / 'main.ku').write_bytes(source)
                save(measure(directory, root, 'main.ku', label, dest, expected))
        for case in examples():
            with tempfile.TemporaryDirectory() as tmp:
                save(measure_example(directory, case, Path(tmp).resolve()))
    summary = dict(scope='stage5_subset', tools=tools,
                   matched=sum(r.get('match', False) for r in records[:156]),
                   corpus=Counter(r.get('failure', 'matched') for r in records[:156]),
                   project_counts=Counter(outcome(r) for r in records[156:]),
                   projects={r['case']: outcome(r) for r in records[156:]})
    (args.out / 'summary.json').write_text(json.dumps(summary, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(summary))
    if any(r.get('failure') in ('stdout', 'exec', 'ir_mismatch', 'filesystem') for r in records):
        raise SystemExit('A compiled application disagrees with its expected behavior')


if __name__ == '__main__':
    main()
