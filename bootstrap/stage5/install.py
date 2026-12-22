#!/usr/bin/env python3
"""Package the verified third-generation core and its project scanner locally."""
from __future__ import annotations

import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import build_flow
import copy_task_http
import graph_bridge
from copy_numeric import copy_numeric
from copy_linked_json import copy_linked_json
from copy_fs import copy_fs
from copy_http import copy_http
import prepare


HERE = Path(__file__).resolve().parent
PROJECT = HERE.parents[1]
MODULE = HERE.relative_to(PROJECT)


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def lookup(root, relative, expected):
    artifact = (root / relative).resolve(strict=True)
    if not artifact.is_relative_to(root) or digest(artifact) != expected:
        raise ValueError(f'artifact differs from the generation receipt: {relative}')
    return artifact


def checked_tools(verified, report, cc):
    inputs = json.loads((verified / 'inputs.json').read_bytes())
    keys = ('source_commit', 'ku_sha256', 'c_compiler', 'c_target', 'c_version_sha256',
            'sanitizers', 'provider_limit')
    if inputs != {key: report[key] for key in keys}:
        raise ValueError('generation inputs differ from verified summary')
    # Run only the locally selected compiler. A receipt is not an executable command.
    path = shutil.which(cc)
    if not path or str(Path(path).absolute()) != report['c_compiler']:
        raise ValueError('C compiler differs from the selected tool')
    version = subprocess.check_output([path, '--version'], timeout=20)
    target = subprocess.check_output([path, '-dumpmachine'], text=True, timeout=20).strip()
    if sha256(version).hexdigest() != report['c_version_sha256'] or target != report['c_target']:
        raise ValueError('C compiler version or target changed')
    return str(Path(path).absolute())


def checked_chain(verified, revision, cc):
    report = json.loads((verified / 'summary.json').read_bytes())
    if (report['status'] != 'passed' or report['source_commit'] != revision or
            report['sanitizers'] != 'required' or not report['comparison']['c_and_plans_identical']):
        raise ValueError('expected a verified, same-source chain with sanitizers')
    compiler = checked_tools(verified, report, cc)
    producer = report['ku_sha256']
    previous = None
    for name in ('stage1', 'stage2', 'stage3'):
        stage = report[name]
        record = json.loads((verified / name / 'complete.json').read_bytes())
        if record['input_sha256'] != producer or record['receipt'] != stage:
            raise ValueError(f'{name} receipt or producer differs')
        for relative, expected in record['files'].items():
            lookup(verified, relative, expected)
        binary = lookup(verified, stage['binary'], stage['sha256'])
        if name != 'stage1':
            ledger = lookup(verified, stage['ledger'], stage['ledger_sha256'])
            proof = json.loads(ledger.read_bytes())
            if (proof['source_commit'] != revision or proof['producer_sha256'] != producer or
                    proof['unresolved'] or stage['sanitizers'] != 'enabled' or
                    'asan_ubsan' not in stage['profiles'] or
                    stage['profiles']['strict_o2']['sha256'] != digest(binary)):
                raise ValueError(f'{name} generation or verification incomplete')
            signatures = {}
            for row in proof['providers']:
                key = tuple(row['key'])
                for kind in ('c', 'plan'):
                    if digest(ledger.with_name(row[kind])) != row[kind + '_sha256']:
                        raise ValueError(f'changed {kind} for {key!r}')
                signatures[key] = (row['c_sha256'], row['plan_sha256'])
            if (len(signatures) != len(proof['providers']) or not signatures or
                    len(signatures) != report['comparison']['providers'] or
                    (previous is not None and signatures != previous)):
                raise ValueError('stage2 and stage3 providers do not match exactly')
            previous = signatures
        producer = stage['sha256']
    # The original absolute tool paths and temporary attempt names stay with
    # the local evidence. The installed copy contains portable identities.
    report.pop('c_compiler')
    for name in ('stage1', 'stage2', 'stage3'):
        report[name].pop('binary')
        report[name].pop('ledger', None)
    return binary, ledger, report, compiler


def copy_graph(to):
    for name in (HERE / 'graph.sources').read_text(encoding='utf-8').splitlines():
        if not name.endswith('.ku') or '..' in Path(name).parts or Path(name).is_absolute():
            raise ValueError(f'bad scanner source name {name!r}')
        (to / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(PROJECT / name, to / name)


def build_scanner(ku, binary, *, capture=None):
    return graph_bridge.build(ku, binary, copy_graph, capture=capture)


def check_scanner_binding(directory):
    # Matching source lists cannot distinguish two versions of the scanner
    # that serialize different native adapter metadata.
    from driver.tests.verify_interop import BASE, prepare as prepare_case
    with tempfile.TemporaryDirectory(prefix='ku-binding-') as tmp:
        project = Path(tmp).resolve()
        prepare_case(project, BASE)
        subprocess.run([directory / 'ku-stage5', 'check', 'src/main.ku', '--root', '.'],
                       cwd=project, check=True, timeout=60, stdin=subprocess.DEVNULL)


def copy_cli_runtime(backend: Path, runtime: Path):
    cli = backend / "c_cli_args.c"
    env = backend / "c_cli_env.c"
    if digest(env) != "c0b07000ab0bbc498797be2bc6d45ff767b32d43b4e208946f10730a971f61d0":
        raise ValueError("CLI environment runtime differs from verified source")
    fs = backend / "c_fs_common.c"
    if not fs.exists():
        fs = HERE / "core/src/backend/c_fs_common.c"
    if sha256(cli.read_bytes()).hexdigest() != "aa1c6b736f2d927ed6686f704ebe6aca04bd84320428020bde436da8140a3a10":
        raise ValueError("CLI argument runtime differs from verified source")
    if sha256(fs.read_bytes()).hexdigest() != "93a62d574878b7d2b5523a78028bf8f88cbfbaecda1260570e37b4659eaa2a12":
        raise ValueError("CLI UTF-8 helper differs from verified source")
    cwd = backend / "c_fs_cwd.c"
    if digest(cwd) != "2c62d09439b79329349525fd5a09a55d8f7ca5f95ed8f025d094d82db661d689":
        raise ValueError("working directory runtime differs from verified source")
    shutil.copyfile(cwd, runtime / "c_fs_cwd.c")
    shutil.copyfile(cli, runtime / "c_cli_args.c")
    shutil.copyfile(env, runtime / "c_cli_env.c")
    data = fs.read_bytes()
    start = data.index(b"static bool ku_fs_utf8_valid(")
    end = data.index(b"\n}", start) + 2
    (runtime / "cli_utf8.h").write_bytes(data[start:end] + b"\n")


def copy_read_base(backend, runtime):
    # Use the exact C implementation from the shipping compiler. The Ku
    # driver only emits the relative locator for the target being built.
    path = backend / 'c.rs'
    if path.is_file():
        data = path.read_bytes().replace(b'\r\n', b'\n')
        start = data.index(b'#if defined(_WIN32)\ntypedef wchar_t KuFsNativeChar;')
        data = data[start:data.index(b'\n"#,', start)]
    else:
        data = (backend / 'relative_fs.h').read_bytes()
    if sha256(data).hexdigest() != '1dd10a77bafe87d136fd509c5e8ea50df8a2adc4f0782479e7ea2b4eabad0665':
        raise ValueError('review the changed executable-relative filesystem runtime')
    (runtime / 'relative_fs.h').write_bytes(data)


def copy_launcher_sources(stage):
    stdin = PROJECT / 'src/runtime/input.c'
    if not stdin.exists():
        stdin = HERE / 'runtime/input.c'
    if digest(stdin) != '75538129cb9e1f8a2a5c96b6a8a2b5147983c733948afea5a67e8486fc70a92e':
        raise ValueError('stdin runtime differs from verified source')
    shutil.copytree(HERE / 'runtime', stage / 'runtime', ignore=shutil.ignore_patterns(
        'task-http', 'input.c', 'c_cli_args.c', 'c_cli_env.c', 'c_fs_cwd.c', 'cli_utf8.h', 'c_fs_write.c', 'c_fs_mkdir.c', 'c_fs_publish.c', 'c_fs_read_dir.c',
        'c_fs_is_file.c', 'c_fs_kind.c', 'c_fs_exists.c', 'c_fs_temp.c', 'c_fs_remove.c', 'c_fs_copy.c', 'c_fs_move.c'))
    shutil.copyfile(stdin, stage / 'runtime/input.c')
    # Package only locked inputs. Do not pick up mutable project state or caches.
    backend = PROJECT / 'src/backend'
    if not (backend / 'c_cli_args.c').exists():
        backend = HERE / 'runtime'
    copy_cli_runtime(backend, stage / 'runtime')
    copy_numeric(backend, stage / 'runtime')
    copy_linked_json(backend, stage / 'runtime')
    copy_read_base(backend, stage / 'runtime')
    copy_fs(backend, stage / 'runtime')
    copy_http(backend, stage / 'runtime')
    source = stage / 'driver'
    for item in ('ku.mod', 'ku.lock', 'src', 'tests'):
        src = HERE / 'driver' / item
        dst = source / item
        dst.parent.mkdir(exist_ok=True)
        if src.is_dir():
            shutil.copytree(src, dst, ignore=shutil.ignore_patterns('.ku', '*.io.lock', '__pycache__'))
        else:
            shutil.copyfile(src, dst)
    return source


def build_launcher(ku, stage, directory):
    source = copy_launcher_sources(stage)
    with tempfile.TemporaryDirectory(prefix='ku-launcher-') as tmp:
        scratch = Path(tmp).resolve() / 'project'
        shutil.copytree(source, scratch)
        subprocess.run([ku, 'i', '--locked'], check=True, cwd=scratch, timeout=60)
        # ku-runtime.d must stay beside the binary after publication.
        binary = directory / 'ku-stage5'
        subprocess.run([ku, 'build', '--release', '--offline', '-o', binary],
                       check=True, cwd=scratch, timeout=120)
        subprocess.run([binary, '--help'], check=True, cwd=scratch, timeout=15,
                       stdout=subprocess.DEVNULL)


def package(verified, ku, out, cc='clang', task_http=None):
    stage = out / MODULE
    stage.mkdir(parents=True)
    core = stage / 'core'
    prepare.export(core)
    with tempfile.TemporaryDirectory(prefix='ku-stage5-input-') as tmp:
        revision, _ = prepare.snapshot(core, Path(tmp) / 'source.git')
    executable, ledger, report, compiler = checked_chain(verified, revision, cc)
    copy_graph(out)
    for name in (*graph_bridge.EXTRAS, 'graph.sources', 'core.json', 'remainder.patch', 'seed.patch', 'README.md', 'prepare.py',
                 'install.py', 'copy_task_http.py', 'verify_task_http.py', 'copy_fs.py', 'copy_numeric.py', 'copy_linked_json.py', 'build_flow.py', 'flow.ku.in', 'flow_enums.ku.in', 'flow_controls.ku.in', 'verify_cases.py',
                 'checked-calls.patch', 'verify_member.py', 'verify_string_field_loop.py', 'verify_countdown.py', 'verify_inline_scope.py', 'verify_inline_arguments.py',
                 'verify_library_consumers.py', 'verify_objects04.py', 'verify_strings_json.py', 'verify_pages.py', 'verify_single_else.py',
                 'fs-temp.patch', 'verify_fs_temp.py', 'fs-remove.patch', 'cli-env.patch', 'verify_cli_env.py',
                 'fs-copy.patch', 'verify_fs_copy.py', 'linked-queue.ku.in', 'dictionary-print.patch', 'verify_dictionary_print.py',
                 'sync-http.in', 'copy_http.py', 'verify_sync_http.py', 'verify_subtool_http.py', 'verify_service_binding.py',
                 'conditional-stores.patch', 'failure-tail.patch', 'computed-keys.patch', 'field-count.patch', 'verify_field_count.py', 'checked-replace.patch', 'verify_checked_replace.py', 'readonly-static.patch', 'clipped-constant.patch', 'field-predicate.patch', 'compound-sub.patch', 'checked-field-rhs.patch', 'bounded-work.patch', 'checked-lhs.patch', 'clone-append.patch', 'checked-arguments.patch', 'verify_checked_arguments.py', 'verify_clone_append.py', 'verify_checked_lhs.py', 'verify_bounded_work.py', 'verify_checked_field_rhs.py', 'verify_compound_sub.py', 'verify_field_predicate.py', 'verify_clipped_constant.py', 'verify_readonly_static.py', 'verify_computed_keys.py', 'verify_rows18.py', 'verify_record_reset.py', 'verify_failure_tail.py', 'verify_guarded_stores.py', 'verify_inferred_arrays.py',
                 'field-stores.patch',
                 'verify_trace.py',
                 'verify_owned_parameter.py',
                 'verify_checked_store.py',
                 'verify_array_transfer.py',
                 'verify_jsonloops.py',
                 'verify_nested_array_transfer.py', 'verify_json_take.py', 'verify_take_memory.py',
                 'verify_flowmove16.py',
                 'verify_indexstr16.py',
                 'verify_jsonaccess.py',
                 'nested-places.patch',
                 'verify_regions16.py',
                 'verify_unit_pair.py',
                 'verify_readonly_strings.py',
                 'verify_json_record.py',
                 'verify_pair_launcher.py',
                 'record-places.patch',
                 'linked-field-read.ku.in',
                 'verify_shadow16.py',
                 'verify_owned_record.py',
                 'verify_empty_fields.py',
                 'verify_read_calls.py',
                 'verify_string_index.py',
                 'verify_projclone.py',
                 'array-stride.patch', 'verify_array_stride.py',
                 'str-bool.patch', 'verify_str_bool.py',
                 'index-fields.patch', 'verify_index_fields.py',
                 'bool-abi.patch', 'verify_bool_abi.py',
                 'bool-fields.patch', 'verify_bool_fields.py', 'verify_product_clone.py',
                 'returned-length.patch', 'verify_returned_length.py',
                 'mixed-clone.patch', 'verify_mixed_clone.py',
                 'queue-expand.patch', 'verify_queue_expand.py',
                 'checked-json-result.patch', 'verify_checked_json_result.py',
                 'checked-concat.patch', 'verify_checked_concat.py',
                 'json-clone.patch', 'verify_json_clone.py',
                 'chain-replace.patch', 'verify_chain_replace.py',
                 'encode-call.patch', 'verify_encode_call.py',
                 'dictionary-path.patch', 'verify_dictionary_path.py',
                 'growing-queue.patch', 'verify_growing_queue.py', 'verify_pad_strings.py',
                 'method-guard.patch', 'verify_method_guard.py',
                 'json-assign.patch', 'verify_json_assign.py',
                 'json-binding.patch', 'verify_binding_tag.py',
                 'bool-arrays.patch', 'verify_bool_arrays.py',
                 'json-null.patch', 'verify_json_null.py',
                 'json-transfer.patch', 'verify_json_transfer.py',
                 'json-view.patch', 'verify_json_view.py', 'verify_json_write.c', 'linked-json-values.ku.in',
                 'json-strings.patch', 'verify_stringify.py',
                 'json-index.patch', 'verify_json_index.py', 'verify_json_index.c',
                 'checked-rhs.patch', 'verify_checked_rhs.py',
                 'json-tag-test.patch', 'verify_json_tag_test.py',
                 'json-child.patch', 'verify_json_child.py',
                 'json-field-key.patch', 'verify_json_field_key.py',
                 'sentinel-while.patch', 'verify_sentinel_while.py',
                 'owned-comparison.patch', 'verify_owned_comparison.py',
                 'fs-move.patch',
                 'fresh-string-predicate.patch', 'verify_fresh_predicate.py', 'checked-json.patch',
                 'array-inference.patch', 'verify_array_inference.py',
                 'owned-literal.patch', 'verify_owned_literal.py',
                 'nested-clone.patch', 'verify_nested_clone.py',
                 'while-checked.patch', 'verify_while_checked.py',
                 'catch-fields.patch', 'verify_catch_fields.py',
                 'visitor-plan.patch', 'verify_visitor_checker.py',
                 'record-visitor.patch', 'verify_record_visitor.py',
                 'root-message.patch',
                 'array-arguments.patch', 'verify_array_arguments.py',
                 'scoped-map.patch', 'verify_scoped_map.py',
                 'for-call.patch', 'verify_for_call.py',
                 'checked-string.patch', 'verify_checked_string.py',
                 'lazy-checked.patch', 'verify_lazy_checked.py',
                 'int-iteration.patch', 'verify_int_iteration.py', 'guard-finally.patch', 'verify_guard_finally.py',
                 'array-rebind.patch', 'verify_array_rebind.py', 'literal-iteration.patch', 'verify_literal_iteration.py',
                 'inclusive-length.patch', 'verify_length.py', 'finally-call.patch', 'verify_finally_call.py', 'verify_fs_remove.py', 'verify_dictionary_logic.py',
                 'frontend.patch', 'array-views.patch', 'range.patch', 'publish.patch', 'lower.patch', 'fs-query.patch', 'fs-exists.patch', 'slice.patch', 'cursor.patch', 'arithmetic.patch', 'bounds.patch', 'literal-flow.patch', 'replace-flow.patch', 'for-guard.patch', 'simple-else.patch',
                 'inline-else.patch', 'verify_inline_else.py', 'json-encode-view.patch', 'json-encode-str.patch', 'verify_json_encode_view.py', 'verify_json_encode_str.py', 'owned-guard.patch', 'verify_owned_guard.py', 'linked-dict.ku.in', 'linked-dict.patch', 'linked-json.patch', 'verify_shapes.py', 'specialize.ku.in', 'shapes.ku.in'):
        shutil.copyfile(HERE / name, stage / name)
    copy_task_http.copy_sources(stage)
    directory = out / 'bin'
    directory.mkdir()
    shutil.copy2(executable, directory / 'ku-bootstrap')
    build_launcher(ku, stage, directory)
    if task_http is not None:
        report['task_http'] = copy_task_http.copy_bundle(task_http, stage / 'runtime/task-http')
    graph = directory / 'ku-graph'
    graph_build = build_scanner(ku, graph)
    if digest(directory / 'ku-bootstrap') != report['stage3']['sha256']:
        raise ValueError('installed compiler does not match the measured Stage3')
    driver = 'tools/compiler_driver/driver.ku'
    imports = subprocess.check_output([graph, driver], cwd=core / 'bootstrap', timeout=60)
    listed = sorted('bootstrap/' + path for path in imports.decode().splitlines())
    if listed != sorted(name for name in prepare.FILES if name.endswith('.ku')):
        raise ValueError('compiler graph and frozen source closure differ')
    report['flow'] = build_flow.build(core, directory, stage / 'flow.ku.in', ledger, compiler)
    check_scanner_binding(directory)
    from verify_single_else import verify_reader
    verify_reader(directory)
    report.update(base_commit=prepare.SPEC['base_commit'], modules=len(listed),
                  test_inputs=prepare.SPEC['test_inputs_sha256'],
                  graph_ku_sha256=digest(ku), graph_sha256=digest(graph),
                  graph_c=graph_build['c_sha256'], graph_stream=graph_build,
                  launcher_ku_sha256=digest(ku), launcher_sha256=digest(directory / 'ku-stage5'))
    providers = {}
    for unit in json.loads(ledger.read_bytes())['providers']:
        path, node = unit['key']
        key = f"{path}#{node}"
        if key in providers:
            raise ValueError(f'duplicate compiler unit {key}')
        providers[key] = [unit['c_sha256'], unit['plan_sha256']]
    (stage / 'provider-sha256.json').write_text(json.dumps(providers, sort_keys=True) + '\n',
                                               encoding='utf-8')
    (stage / 'chain.json').write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8')
    records = {file.relative_to(out).as_posix(): digest(file)
               for file in sorted(out.rglob('*')) if file.is_file()}
    (out / 'sha256.json').write_text(json.dumps(records, indent=2) + '\n', encoding='utf-8')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--verified', required=True, type=Path, help='output of prepare.py --verify')
    parser.add_argument('--ku', required=True, type=Path, help='installed CLI to build the Ku graph scanner')
    parser.add_argument('--out', required=True, type=Path, help='new private installation directory')
    parser.add_argument('--cc', default='clang', help='local C compiler used during verification')
    parser.add_argument('--task-http', type=Path,
                        help='optional sealed Task HTTP bundle for this target')
    args = parser.parse_args()
    if os.name == 'nt':
        parser.error('the ku-stage5 launcher currently targets macOS and Linux')
    if os.path.lexists(args.out):
        parser.error('refusing to replace an existing installation')
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.out.absolute().parent) as tmp:
        staged = Path(tmp).resolve() / 'app'
        package(args.verified.resolve(strict=True), args.ku.resolve(strict=True), staged, args.cc, args.task_http)
        staged.rename(args.out)
    print(args.out.absolute() / 'bin/ku-stage5')


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        sys.exit(f'bootstrap install: {error}')
