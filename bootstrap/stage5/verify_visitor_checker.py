#!/usr/bin/env python3
"""Exercise bootstrap/tools/link_c.py visitor plans without invoking any compiler or linker."""
import argparse
import copy
from dataclasses import dataclass
from hashlib import sha256
import importlib.util
import json
from pathlib import Path
import sys


sys.dont_write_bytecode = True


def load(name, path):
    path = path.resolve(strict=True)
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise ValueError(f'expected the materialized bootstrap/tools/link_c.py at {path}')
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


def require(ok, message):
    if not ok:
        raise AssertionError(message)


def reject(link, detail, action, *args):
    try:
        action(*args)
    except link.LinkError as exc:
        require(detail in str(exc), (detail, str(exc)))
    else:
        raise AssertionError(('accepted invalid input', detail))


@dataclass(frozen=True)
class MemoryFile:
    name: str
    data: bytes

    def read_bytes(self):
        return self.data

    def read_text(self, encoding):
        return self.data.decode(encoding)


def visitor(unit=1):
    return {
        'kind': 'RecordViewVisitor', 'source_name': 'fn',
        'source_path': 'relay.ku', 'node': 7, 'passing': 'value',
        'c_type': f'KuBootstrapRecordVisitor_m{unit}_7',
        'nominals': [
            {'source_path': 'model.ku', 'node': 2, 'c_type': f'KuStruct_m{unit + 1}_2'},
            {'source_path': 'rows.ku', 'node': 5, 'c_type': f'KuStruct_m{unit + 2}_5'},
        ],
    }


NULL_RESULT = {
    'kind': 'Builtin', 'source_name': 'null', 'source_path': None, 'node': 0,
    'passing': 'value', 'c_type': 'KuBootstrapResultNull',
}


def declaration(param, dependency=False):
    return {
        'source_path': 'relay.ku', 'node': 10, 'source_name': 'Dispatch',
        'symbol': 'ku_value_dependency_m4_10' if dependency else 'ku_linked_null_10',
        'signature': {'parameters': [param], 'result': NULL_RESULT, 'returns_result': True},
    }


def plan(link, ref, dependency=False):
    public = declaration(ref)
    deps = []
    if dependency:
        deps.append(declaration(ref, True))
        public.update(source_path='main.ku', node=11, source_name='main', symbol='ku_linked_null_11')
        public['signature']['parameters'] = []
    fixture = {'schema': link.PLAN, 'mode': 'linked-null', 'export': public, 'dependencies': deps}
    name = public['source_path']
    # Include only the tokens needed for the Python unit's lexical C alias selection.
    # Actual production emission and C11 execution are tested by verify_record_visitor.py.
    body = [ref['c_type']]
    for field in ref.get('nominals', []):
        body.extend(prefix + field['c_type'] for prefix in ('', 'KuArray_', 'KuBootstrapResult_'))
    return link.Unit.read(MemoryFile(name+'.plan.json', json.dumps(fixture).encode()),
                          MemoryFile(name+'.c', ' '.join(body).encode()))


def check_identity(link):
    raw = visitor()
    ref = link.TypeRef.read(raw, 'visitor')
    require(ref.identity == ('record_view_visitor', ('model.ku', 2), ('rows.ku', 5)), ref)
    require(ref.callback_nominals == ('KuStruct_m2_2', 'KuStruct_m3_5'), ref)
    require(ref.semantic() == link.TypeRef.read(visitor(4), 'moved').semantic(),
            'local unit rotation must preserve nominal identity')
    source, target = plan(link, visitor(4), True), plan(link, raw)
    aliases = link.checked_aliases([source, target])
    require(aliases[source.export.key][source.dependencies[0].symbol] ==
            link.canonical_symbol(target.export.key), aliases)
    for unit, origin in ((source, visitor(4)), (target, raw)):
        mapped = link.carrier_aliases(unit)
        for row in origin['nominals']:
            canonical = 'KuStruct_' + link.canonical_symbol((row['source_path'], row['node']))
            for prefix in ('', 'KuArray_', 'KuBootstrapResult_'):
                require(mapped[prefix + row['c_type']] == prefix + canonical, mapped)
    wrapper = link.wrapper(target, False)
    required = ('typedef KuBootstrapResult_KuStruct_m2_2 (*ku_bootstrap_callback_entry_0)'
                '(KuStruct_m2_2, const KuArray_KuStruct_m3_5*, int64_t, bool, KuProjectionString);',
                '_Generic((KuBootstrapRecordVisitor_m1_7)0, ku_bootstrap_callback_entry_0: 1, default: 0)',
                '_Generic(&ku_linked_null_10, ku_bootstrap_signature_0: 1, default: 0)')
    for line in required:
        require(line in wrapper, ('missing ABI check', line, wrapper))
    require('KuLocalAppendFailure' not in wrapper and 'offsetof(' not in wrapper, wrapper)
    # Same two layouts in the wrong order, or a distinct record from another module.
    for mode in ('swapped', 'other-module'):
        alternate = visitor(4)
        if mode == 'swapped':
            alternate['nominals'].reverse()
        else:
            alternate['nominals'][1]['source_path'] = 'twin.ku'
        reject(link, 'signature mismatch', link.checked_aliases,
               [target, plan(link, alternate, True)])
    conflict = visitor()
    conflict['nominals'][1].update(node=2, c_type='KuStruct_m2_2')
    reject(link, 'conflicting C carrier', link.carrier_aliases, plan(link, conflict))


def check_rejections(link):
    ref = visitor()
    for wrong in ([], ref['nominals'][:1], ref['nominals'] + ref['nominals'][:1]):
        reject(link, 'two ordered nominal callback arguments', link.TypeRef.read,
               dict(ref, nominals=wrong), 'wrong count')
    missing = visitor()
    del missing['nominals']
    reject(link, 'requires exactly these fields', link.TypeRef.read, missing, 'missing')
    for case in (dict(ref, node=33), dict(ref, c_type='KuBootstrapIntArenaCallback_m1_7'),
                 dict(ref, passing='view', c_type='const KuBootstrapRecordVisitor_m1_7*')):
        reject(link, 'requires the typed carrier', link.TypeRef.read, case, 'mismatch')
    reject(link, 'requires the typed carrier', link.TypeRef.read, ref, 'checked result', True)
    for position in range(2):
        mismatch = visitor()
        mismatch['nominals'][position]['node'] = 99
        reject(link, 'nominal C carrier', link.TypeRef.read, mismatch, 'mismatch')
    reject(link, 'callback carrier cannot be a returned value', link.Signature.read,
           {'parameters': [], 'result': ref, 'returns_result': False}, 'escape')


def check_legacy(link, previous):
    for kind, prefix in (('IntResultArenaCallback', 'KuBootstrapIntArenaCallback_'),
                         ('IntResultAppendCallback', 'KuBootstrapIntAppendCallback_')):
        item = dict(visitor(), kind=kind, c_type=prefix+'m1_7')
        unit = plan(link, item)
        code = link.wrapper(unit, False)
        require('KuLocalAppendFailure' in code and 'offsetof(' in code, kind)
        if previous is not None:
            before = plan(previous, copy.deepcopy(item))
            require(code == previous.wrapper(before, False), ('legacy wrapper changed', kind))
            require(unit.export.signature.semantic() == before.export.signature.semantic(), kind)
            require(link.carrier_aliases(unit) == previous.carrier_aliases(before), kind)
    if previous is not None:
        reject(previous, 'requires exactly these fields', previous.TypeRef.read, visitor(), 'before')


def check_real(link, pairs):
    counts = 0
    for planfile, codefile in pairs:
        unit = link.Unit.read(planfile, codefile)
        link.carrier_aliases(unit)
        code = link.wrapper(unit, False)
        for decl in (unit.export, *unit.dependencies):
            for ref in decl.signature.parameters:
                if ref.identity[0] == 'record_view_visitor':
                    require(f'_Generic(({ref.c_type})0, ' in code, (planfile, ref))
                    counts += 1
    require(not pairs or counts > 0, 'supplied plans do not exercise the new visitor type')
    return counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('checker', type=Path, help='materialized patched link_c.py')
    parser.add_argument('--previous', type=Path, help='unpatched checker to verify the differential')
    parser.add_argument('--unit', nargs=2, action='append', default=[], type=Path,
                        metavar=('PLAN', 'C'), help='add a real plan and its emitted C for read-only checking')
    args = parser.parse_args()
    checker = load('ku_test_linker_after', args.checker)
    previous = load('ku_test_linker_before', args.previous) if args.previous else None
    check_identity(checker)
    check_rejections(checker)
    check_legacy(checker, previous)
    seen = check_real(checker, args.unit)
    print(json.dumps({'checker_sha256': sha256(args.checker.read_bytes()).hexdigest(),
                      'legacy_differential': previous is not None, 'visitor_plan_checks': 'passed',
                      'real_visitor_references': seen, 'compiled': False}))


if __name__ == '__main__':
    main()
