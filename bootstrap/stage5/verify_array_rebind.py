#!/usr/bin/env python3
"""Check array ownership transfer when a local is reassigned from a record field."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile


ROWS = '''struct Rows {
    paths: [str]
    title: str
}
'''
LIVE = ROWS + '''fn main(): null! {
    paths: [str] = []
    paths = paths.push("dispose-" + "me")
    incoming: [str] = []
    incoming = incoming.push("new-" + "雪")
    owner = Rows {paths:incoming, title:"still-" + "live"}
    paths = owner.paths
    println(owner.title)
    println(paths[0])
    paths = paths.push("last")
    println(paths.len())
    return ok(null)
}
'''
NESTED = LIVE.replace('fn main', 'struct Page { rows: Rows }\nfn main').replace(
    '    paths = owner.paths\n    println(owner.title)',
    '    page = Page {rows:owner}\n    paths = page.rows.paths\n    println(page.rows.title)')
MOVED = LIVE.replace('    paths = paths.push("dispose-" + "me")\n    incoming: [str] = []\n', '').replace(
    '    incoming = incoming.push', '    paths = paths.push').replace('paths:incoming', 'paths:paths')
INTS = '''struct Batch {
    entries: [int]
    size: int
}
fn main(): null! {
    items: [int] = [11,22]
    batch = Batch { entries:items, size:2 }
    items = batch.entries
    items = items.push(33)
    println(batch.size)
    println(items[1])
    println(items[2])
    return ok(null)
}
'''
RECORDS = '''struct Row { name: str }
struct Group {
    entries: [Row]
    label: str
}
fn main(): null! {
    items: [Row] = []
    items = items.push(Row {name:"first-" + "row"})
    group = Group {entries:items, label:"group-" + "name"}
    items = group.entries
    items = items.push(Row {name:"second-" + "row"})
    println(group.label)
    println(items[0].name)
    println(items[1].name)
    return ok(null)
}
'''
# Keep the same recursive handoff as packages/tree.ku. A child can fail
# before returning its header or its parent can fail after the assignment.
TREE = '''struct TreeEntries {
    paths: [str]
    visited: int
}
fn collect(depth: int, stop: int, input: TreeEntries): TreeEntries! {
    if (depth > 2) fail "too deep"
    count = input.visited
    paths = input.paths
    for i in 2 {
        if (depth < 2 && i == 0) {
            nested = collect(depth+1, stop, TreeEntries {paths:paths, visited:count})?
            count = nested.visited
            paths = nested.paths
            if (depth == stop) fail "after transfer"
        } else {
            paths = paths.push("leaf-" + str(depth))
            count += 1
            if (depth == stop) fail "inside child"
        }
    }
    return ok(TreeEntries {paths:paths, visited:count})
}
fn Walk(stop: int): null! {
    empty: [str] = []
    result = collect(0, stop, TreeEntries {paths:empty, visited:0})?
    println(result.visited)
    println(result.paths.len())
    println(result.paths[0])
    println(result.paths[3])
    return ok(null)
}
fn Attempt(stop: int): null! {
    try { Walk(stop)? }
    catch (issue) { println(issue.message) }
    return ok(null)
}
fn main(): null! {
    Attempt(2)?
    Attempt(1)?
    Attempt(0)?
    Attempt(9)?
    return ok(null)
}
'''
# Source, provider, C array spelling, prior diagnostic, expected output.
VALID = {
    'restore': (MOVED, 'main', 'KuGuardStringArray', 'linked_move_append', 'still-live\nnew-雪\n2\n'),
    'replace': (LIVE, 'main', 'KuGuardStringArray', 'linked_rebind_type', 'still-live\nnew-雪\n2\n'),
    'nested': (NESTED, 'main', 'KuGuardStringArray', 'linked_rebind_type', 'still-live\nnew-雪\n2\n'),
    'integer': (INTS, 'main', 'KuArrayInt', 'linked_move_append', '2\n22\n33\n'),
    'records': (RECORDS, 'main', 'KuArray_', 'linked_move_append', 'group-name\nfirst-row\nsecond-row\n'),
    'tree': (TREE, 'collect', 'KuGuardStringArray', 'linked_move_append',
             'inside child\nafter transfer\nafter transfer\n4\n4\nleaf-2\nleaf-0\n'),
}
BAD = {
    'view': (ROWS + '''fn Bad(&owner: Rows): null! {
    paths: [str] = []
    paths = owner.paths
    println(paths.len())
    return ok(null)
}
''', 'Bad', 'linked_rebind_type'),
    'different-element': (ROWS + '''fn Bad(owner: Rows): null! {
    paths: [int] = []
    paths = owner.paths
    return ok(null)
}
''', 'Bad', 'linked_rebind_type'),
    'different-record': (RECORDS.replace('struct Group', 'struct Other { name: str }\nstruct Group').replace(
        '    items = group.entries', '    other: [Other] = []\n    other = group.entries'),
        'main', 'linked_rebind_type'),
    'double-move': (MOVED.replace('    println(owner.title)', '    paths = owner.paths'),
                    'main', 'linked_moved_member'),
    'read-moved-field': (MOVED.replace('println(owner.title)', 'println(owner.paths.len())'),
                         'main', 'linked_moved_member'),
    'push-dead': (MOVED.replace('    paths = owner.paths', '    paths = paths.push("again")'),
                  'main', 'linked_move_append'),
    'push-other': (LIVE.replace('    paths = owner.paths', '    paths = incoming.push("other")'),
                   'main', 'linked_move_append'),
    'immutable': (ROWS + '''fn Bad(owner: Rows, paths: [str]): null! {
    paths = owner.paths
    return ok(null)
}
''', 'Bad', 'immutable_parameter'),
}
SIMPLE = '''fn main(): null! {
    values: [str] = []
    values = values.push("one")
    println(values.len())
    return ok(null)
}
'''
VALID['literal'] = (SIMPLE, 'main', None, 'linked_move_append', '1\n')
GROW = '''fn main(): null! {
    values: [str] = []
    for i in 12 {
        values = values.push("雪")
        values = values.push("")
    }
    println(values.len())
    println(values[0])
    println(values[21])
    println(values[22])
    return ok(null)
}
'''
VALID['grow'] = (GROW, 'main', None, 'linked_move_append', '24\n雪\n\n雪\n')
UNCHANGED = {
    'scalar': 'fn main(): null! { println(42) return ok(null) }\n',
    'push': SIMPLE.replace('"one"', '"one" + "!"'),
}


def run(cwd, *argv, error=None, timeout=90):
    result = subprocess.run(argv, cwd=cwd, stdin=subprocess.DEVNULL, capture_output=True, timeout=timeout)
    if error is None:
        if result.returncode == 0 and not result.stderr:
            return result.stdout
    elif result.returncode == 1 and not result.stdout and ('|' + error + '|').encode() in result.stderr:
        return result.stderr
    raise ValueError((cwd.name, argv, result.returncode, error, result.stdout[:250], result.stderr[:500]))


def emit(cwd, core, name, error=None):
    return tuple(run(cwd, core, op, 'modules.txt', name, error=error)
                 for op in ('emit-unit-plan', 'emit-unit'))


def check_transfer(key, code, carrier):
    # A transfer must clear the exact same lvalue. In the tree case the
    # declaration from input.paths is also a transfer, so check the second one.
    text = code.decode('utf-8')
    pattern = (r'^    (?P<target>[lt][0-9]+) = (?P<source>[^;\n]+\.f[0-9]+\)*);\n'
               r'    (?P=source) = \((?P<type>' + carrier + r'\w*)\)\{0\};$')
    matches = list(re.finditer(pattern, text, re.M))
    if not matches:
        raise ValueError((key, 'missing array header transfer and source clear'))
    match = matches[-1]
    target = match['target']
    if key == 'tree' and (len(matches) != 2 or matches[0]['target'] != target):
        raise ValueError('tree must transfer both field headers into the same local')
    if key == 'nested' and match['source'].count('.f') != 2:
        raise ValueError('wrong nested field')
    if carrier == 'KuGuardStringArray':
        drop = 'ku_managed_source_drop'
    elif carrier == 'KuArrayInt':
        drop = 'ku_linked_view_int_array_drop'
    else:
        drop = 'ku_linked_view_' + match['type'][len('KuArray_'):] + '_drop'
    release = '    ' + drop + '(&' + target + ');\n'
    if key in ('replace', 'nested') and not text[:match.start()].endswith(release):
        raise ValueError((key, 'old live destination not dropped before replacement'))
    if release not in text[match.end():]:
        raise ValueError((key, 'missing destination cleanup'))
    if 'ku_linked_str_array_clone_strings(' in text:
        raise ValueError((key, 'unexpected full array snapshot'))


def binaries(root, args, expected):
    app = root / 'main.ku'
    driver = args.stage / 'bin/ku-stage5'
    detached = root / 'detached'
    detached.mkdir()
    oracle, linked = detached / 'oracle', detached / 'linked'
    run(root, args.ku, 'build', '--release', '--offline', app, '-o', oracle)
    run(root, driver, 'build', app, '--cc', args.cc, '-o', linked)
    programs = [oracle, linked]
    if args.sanitize:
        dest = root / 'emitted'
        run(root, driver, 'emit-c', app, '-o', dest)
        checked = detached / 'sanitized'
        run(root, args.cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
            '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', dest / 'include',
            *sorted(dest.glob('provider-*/unit.c')), '-o', checked)
        programs.append(checked)
    app.rename(root / 'removed.txt')
    for exe in programs:
        result = run(detached, exe, timeout=8)
        if result != expected.encode('utf-8'):
            raise ValueError((root.name, exe, result, expected))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('core', type=Path)
    parser.add_argument('--previous', type=Path, required=True, help='unmodified ku-bootstrap')
    parser.add_argument('--stage', type=Path, help='installation containing bin/ku-stage5')
    parser.add_argument('--ku', type=Path, help='Rust compiler for native differential checks')
    parser.add_argument('--cc', default='cc')
    parser.add_argument('--sanitize', action='store_true')
    opts = parser.parse_args()
    if bool(opts.stage) != bool(opts.ku) or (opts.sanitize and not opts.stage):
        parser.error('use --stage and --ku together for binary checks')
    for path in ('core', 'previous', 'ku', 'stage'):
        if getattr(opts, path):
            setattr(opts, path, getattr(opts, path).resolve(strict=True))
    if opts.stage and opts.core.read_bytes() != (opts.stage / 'bin/ku-bootstrap').read_bytes():
        parser.error('installed core differs from tested core')
    with tempfile.TemporaryDirectory(prefix='ku-array-rebind-') as temp:
        for name in (*VALID, *BAD, *UNCHANGED):
            folder = Path(temp).resolve() / name
            folder.mkdir()
            (folder / 'modules.txt').write_bytes(b'main.ku\n')
            source = UNCHANGED[name] if name in UNCHANGED else (BAD if name in BAD else VALID)[name][0]
            (folder / 'main.ku').write_text(source, encoding='utf-8')
            if name in BAD:
                _, function, error = BAD[name]
                emit(folder, opts.core, function, error)
            elif name in UNCHANGED:
                if emit(folder, opts.core, 'main') != emit(folder, opts.previous, 'main'):
                    raise ValueError((name, 'unchanged program generated different plan or C'))
            else:
                _, function, carrier, old, expected = VALID[name]
                emit(folder, opts.previous, function, old)
                plan, code = emit(folder, opts.core, function)
                if json.loads(plan)['mode'] != 'linked-null':
                    raise ValueError((name, 'unexpected lowering mode'))
                if carrier is not None:
                    check_transfer(name, code, carrier)
                if opts.stage:
                    binaries(folder, opts, expected)
            print(name, 'verified', flush=True)


if __name__ == '__main__':
    main()
