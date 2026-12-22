#!/usr/bin/env python3
"""Materialize an exact private Ku core or verify three compiler generations."""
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

HERE = Path(__file__).resolve().parent
SPEC = json.loads((HERE / 'core.json').read_text(encoding='utf-8'))
FILES = SPEC['files_sha256']
# Fixture inputs are bound separately. They are read only by the regression
# oracle, never imported into the compiler or part of its source snapshot.
EXPORTED = {**FILES, **SPEC['test_inputs_sha256']}
DRIVER = Path('bootstrap/tools/compiler_driver')
for name in EXPORTED:
    if any(part in ('', '.', '..') for part in name.split('/')) or ':' in name or '\\' in name:
        raise ValueError(f'invalid compiler input path {name!r}')


def validate(root):
    for path, digest in EXPORTED.items():
        file = root / path
        if file.resolve() != file or not file.is_file() or sha256(file.read_bytes()).hexdigest() != digest:
            raise ValueError(f'wrong or missing compiler source {file}')


def export(dest):
    if dest.exists():
        validate(dest)
        return
    dest.parent.mkdir(parents=True, exist_ok=True)
    revision = SPEC['base_commit']
    with tempfile.TemporaryDirectory(dir=dest.parent) as temporary:
        root = Path(temporary)
        local = HERE / 'core'
        if local.is_dir():
            validate(local)
        for path, digest in EXPORTED.items():
            file = root / path
            file.parent.mkdir(parents=True, exist_ok=True)
            if local.is_dir():
                shutil.copyfile(local / path, file)
                continue
            if path in ('bootstrap/semantics/linked_json_values.ku', 'bootstrap/semantics/linked_queue.ku',
                        'bootstrap/semantics/linked_field_read.ku'):
                template = Path(path).stem.replace('_', '-') + '.ku.in'
                data = (HERE / template).read_bytes()
                if sha256(data).hexdigest() != digest:
                    raise ValueError(f'unexpected lowering input {path}')
                file.write_bytes(data)
                continue
            data = subprocess.check_output(['git', '--no-replace-objects', 'show', f'{revision}:{path}'],
                                           cwd=HERE, timeout=20)
            if sha256(data).hexdigest() != SPEC['base_files_sha256'].get(path, digest):
                raise ValueError(f'unexpected source at {revision}:{path}')
            file.write_bytes(data)
        if not local.is_dir():
            subprocess.run(['git', 'apply', '--no-index', HERE / 'remainder.patch', HERE / 'seed.patch',
                            HERE / 'frontend.patch', HERE / 'array-views.patch'],
                           cwd=root, check=True, timeout=20)
            # The range lowering uses the ownership bindings from the pinned passes above.
            subprocess.run(['git', 'apply', '--no-index', HERE / 'range.patch', HERE / 'publish.patch'],
                           cwd=root, check=True, timeout=20)
            # The string providers share the link table populated by publish.patch.
            subprocess.run(['git', 'apply', '--no-index', HERE / 'lower.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'fs-query.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'slice.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'cursor.patch', HERE / 'arithmetic.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'bounds.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'literal-flow.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'replace-flow.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'for-guard.patch', HERE / 'simple-else.patch',
                            HERE / 'inline-else.patch', HERE / 'owned-guard.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'linked-dict.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'linked-json.patch', HERE / 'json-encode-view.patch',
                            HERE / 'fs-exists.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'checked-calls.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'json-encode-str.patch', HERE / 'fs-temp.patch', HERE / 'fs-remove.patch',
                            HERE / 'inclusive-length.patch', HERE / 'finally-call.patch', HERE / 'cli-env.patch', HERE / 'array-rebind.patch',
                            HERE / 'literal-iteration.patch', HERE / 'fs-copy.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'fresh-string-predicate.patch',
                            HERE / 'checked-json.patch', HERE / 'guard-finally.patch'],
                           cwd=root, check=True, timeout=20)
            # The compiler manifest is capped at 64 source modules. Its small,
            # acyclic loader can host a separate linked statement fragment.
            dictionary = (HERE / 'linked-dict.ku.in').read_bytes()
            imports, fragment = dictionary.split(b'// Local integer dictionaries')
            manifest = root / 'bootstrap/semantics/project_manifest.ku'
            manifest.write_bytes(imports + manifest.read_bytes() + b'\n// Local integer dictionaries' + fragment)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'int-iteration.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'lazy-checked.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'checked-string.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'for-call.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'scoped-map.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'array-arguments.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'root-message.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'record-visitor.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'visitor-plan.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'array-inference.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'catch-fields.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'while-checked.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'nested-clone.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'owned-literal.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'fs-move.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'owned-comparison.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'sentinel-while.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'json-field-key.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'json-child.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'json-tag-test.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'checked-rhs.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'json-index.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'json-strings.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'json-view.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'json-transfer.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'json-null.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'bool-arrays.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'json-binding.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'json-assign.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'method-guard.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'growing-queue.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'dictionary-path.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'encode-call.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'chain-replace.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'json-clone.patch'],
                           cwd=root, check=True, timeout=20)
            # These passes share the source module's types. They are included
            # in the same per-file hashes and in every compiler generation.
            shapes = (HERE / 'shapes.ku.in').read_bytes()
            boundary = b'fn LowerClosedObjects('
            helpers, lower = shapes.split(boundary)
            signatures = (HERE / 'specialize.ku.in').read_bytes()
            # Keep every unit within the original lexer and manifest limits.
            with (root / 'bootstrap/stage2/ast.ku').open('ab') as stream:
                stream.write(helpers)
            with (root / 'bootstrap/stage3/signature_tokens.ku').open('ab') as stream:
                stream.write(signatures + b'\n' + boundary + lower)
            # The shape filter in signature_tokens exists only after the append above.
            subprocess.run(['git', 'apply', '--no-index', HERE / 'dictionary-print.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'checked-concat.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'checked-json-result.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'queue-expand.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'mixed-clone.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'returned-length.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'bool-fields.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'bool-abi.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'index-fields.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'str-bool.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'array-stride.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'record-places.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'nested-places.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'field-stores.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'conditional-stores.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'failure-tail.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'computed-keys.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'field-count.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'checked-replace.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'readonly-static.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'clipped-constant.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'field-predicate.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'compound-sub.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'checked-field-rhs.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'bounded-work.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'checked-lhs.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'clone-append.patch'],
                           cwd=root, check=True, timeout=20)
            subprocess.run(['git', 'apply', '--no-index', HERE / 'checked-arguments.patch'],
                           cwd=root, check=True, timeout=20)
        validate(root)
        root.rename(dest)


def snapshot(root, bare):
    # The existing verifier uses git show for every generation. Give it only
    # the hash-checked source set, never the caller's checkout or index.
    validate(root)
    env = {k: v for k, v in os.environ.items() if not k.startswith('GIT_')}
    subprocess.run(['git', 'init', '--quiet', '--bare', '--template=', '--object-format=sha1', bare],
                   check=True, cwd=bare.parent, env=env, timeout=15)
    env.update(GIT_DIR=str(bare), GIT_WORK_TREE=str(root), GIT_OPTIONAL_LOCKS='0')
    message = b'KU-DEV-02 compiler input\n'
    stream = bytearray(b'commit refs/heads/codex/bootstrap-input\n'
                       b'committer Ku <bootstrap@invalid.example> 1700000000 +0000\n'
                       b'data %d\n%s' % (len(message), message))
    for name in sorted(FILES):
        data = (root / name).read_bytes()
        stream.extend(b'M 100644 inline %s\ndata %d\n%s\n' % (name.encode('ascii'), len(data), data))
    stream.extend(b'\ndone\n')
    subprocess.run(['git', 'fast-import', '--quiet'], cwd=root, env=env,
                   input=bytes(stream), check=True, timeout=30)
    revision = subprocess.check_output(['git', 'rev-parse', 'refs/heads/codex/bootstrap-input'],
                                       cwd=root, env=env, timeout=15, text=True).strip()
    return revision, env


def verify(root, ku, out, cc):
    with tempfile.TemporaryDirectory(prefix='ku-verified-input-') as temporary:
        revision, env = snapshot(root, Path(temporary) / 'frozen.git')
        print('isolated source snapshot', revision, flush=True)
        cmd = [sys.executable, '-B', root / DRIVER / 'selfhost/verify.py',
               '--repo', root, '--revision', revision, '--ku', ku.resolve(strict=True), '--cc', cc,
               '--limit', '900', '--sanitizers', 'required', '--output-dir', out]
        subprocess.run(cmd, check=True, env=env, cwd=root)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('core', type=Path)
    parser.add_argument('--verify', type=Path, help='write exact per-generation evidence here')
    parser.add_argument('--ku', type=Path, help='explicit installed stage-0 path')
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    if args.verify and not args.ku:
        parser.error('--verify requires --ku')
    root = args.core.resolve()
    export(root)
    if args.verify:
        verify(root, args.ku, args.verify.resolve(), args.cc)


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f'bootstrap preparation: {error}')
