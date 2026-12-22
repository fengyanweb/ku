"""Compile the structured IR inspection module with the standalone Ku core."""
from __future__ import annotations

from collections import deque
from hashlib import sha256
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def build(core, directory, source, ledger, cc):
    sys.path.insert(0, str(core / 'bootstrap/tools'))
    import build_program
    import link_c

    producer = directory / 'ku-bootstrap'
    binary = directory / 'ku-flow'
    cached = {}
    for row in json.loads(ledger.read_bytes())['providers']:
        cached[tuple(row['key'])] = row
    available = {}
    for name, provider in link_c.BUILTIN_PROVIDERS.items():
        unit, includes = provider()
        available[unit.export.key] = unit, includes, name

    with tempfile.TemporaryDirectory(prefix='ku-stage5-lower-') as tmp:
        root = Path(tmp).resolve()
        for file in (core / 'bootstrap').rglob('*.ku'):
            copy = root / file.relative_to(core / 'bootstrap')
            copy.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(file, copy)
        token_hash = sha256((root / 'stage3/parser.ku').read_bytes()).hexdigest()
        shutil.copyfile(source, root / 'flow.ku')
        enum = source.with_name('flow_enums.ku.in')
        shutil.copyfile(enum, root / 'flow_enums.ku')
        controls = source.with_name('flow_controls.ku.in')
        shutil.copyfile(controls, root / 'flow_controls.ku')
        paths = subprocess.check_output([directory / 'ku-graph', 'flow.ku'],
                                        cwd=root, timeout=30).decode().splitlines()
        entry = build_program.emit_unit(producer, root, paths, paths[0], 'main', 0)
        units = {entry.export.key: entry}
        headers = {}
        pending = deque(entry.dependencies)
        reused = 0
        builtins = 0
        while pending:
            request = pending.popleft()
            key = request.key
            if key in available:
                unit, includes, builtin = available[key]
                if (request.source_name != builtin.rsplit('.', 1)[1] or
                        request.symbol != 'ku_linked_dep_' + builtin.replace('.', '_')):
                    raise ValueError(f'builtin identity mismatch for {key!r}')
            if key in units:
                continue
            if key in available:
                headers.update(includes)
                builtins += 1
            elif key in cached:
                # Only reuse the parser if the per-function hashes, source,
                # nominal identities and typed dependency signatures agree.
                row = cached[key]
                for kind in ('plan', 'c'):
                    file = ledger.with_name(row[kind])
                    if sha256(file.read_bytes()).hexdigest() != row[kind + '_sha256']:
                        raise ValueError(f'changed {kind} for IR dependency {key}')
                if sha256((root / key[0]).read_bytes()).hexdigest() != row['source_sha256']:
                    raise ValueError(f'IR parser source drift at {key}')
                unit = link_c.Unit.read(ledger.with_name(row['plan']), ledger.with_name(row['c']))
                reused += 1
            elif key[0] in paths:
                unit = build_program.emit_unit(producer, root, paths, key[0], request.source_name, len(units))
            else:
                raise ValueError(f'missing IR dependency {key!r}')
            if (unit.export.key != key or (key not in available and unit.export.source_name != request.source_name) or
                    len(units) >= 768):
                raise ValueError(f'invalid IR closure at {key!r}')
            units[key] = unit
            pending.extend(unit.dependencies)

        providers = list(units.values())
        aliases = link_c.checked_aliases(providers)
        caller = link_c.program_caller(entry.export)
        link_c.link(providers, aliases, binary, entry.export.key, caller, cc, [], [], 120, headers)
    return {'sha256': sha256(binary.read_bytes()).hexdigest(), 'providers': len(providers),
            'cached': reused, 'builtins': builtins, 'new': len(providers) - reused - builtins,
            'source_sha256': sha256(source.read_bytes()).hexdigest(), 'token_reader_sha256': token_hash,
            'enum_sha256': sha256(enum.read_bytes()).hexdigest(),
            'controls_sha256': sha256(controls.read_bytes()).hexdigest()}
