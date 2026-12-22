#!/usr/bin/env python3
"""Exercise owning KuValue! results, the actual linked ABI and failed return cleanup."""
import argparse
import json
from pathlib import Path
import re
import shutil
from tempfile import TemporaryDirectory

import verify_finally_call
from verify_finally_call import binaries, run
from verify_int_iteration import emit

# The return in Declarations is the same nested checked decode as the native
# declaration loader. Forward intentionally has neither JSON parameters nor
# a user-declared local owner. It still needs the JSON checked-result ABI.
PROGRAM = r'''fn Document(stop:bool):str! {
    if (stop) fail "document"
    return ok("{\"aliases\":{\"word\":\"int\"},\"functions\":[{\"name\":\"Ku\"}]}")
}
fn Declarations(stop:bool):KuValue! {
    return ok(json.decode(Document(stop)?)?)
}
fn Forward(stop:bool):KuValue! {
    return Declarations(stop)
}
fn Decode(raw:str):KuValue! {
    return json.decode(raw)
}
fn Pass(root:KuValue):KuValue! {
    return ok(root)
}
fn Child(root:KuValue):KuValue! {
    return ok(root["functions"]?)
}
fn Relay(root:KuValue):KuValue! {
    return Child(root)
}
fn First(rows:KuValue):KuValue! {
    return ok(rows[0]?)
}
fn Keep(&value:KuValue):KuValue! {
    return ok(value.clone())
}
fn Later(stop:bool):str! {
    if (stop) fail "later"
    return ok("!")
}
fn Show(row:KuValue, suffix:str):null! {
    println(row["name"]?.as_str()?)
    println(suffix)
    return ok(null)
}
fn Exercise(stop:bool):null! {
    raw = Forward(false)?
    retained = Keep(raw)?
    whole = Pass(raw)?
    println(json.encode(whole)?)
    rows = Relay(retained)?
    Show(First(rows)?, Later(stop)?)?
    return ok(null)
}
fn main():null! {
    Exercise(false)?
    try { Exercise(true)? } catch(issue) { println(issue.message) }
    try { rejected = Forward(true)? println(json.encode(rejected)?) }
    catch(issue) { println(issue.message) }
    try { broken = Decode("{")? println(json.encode(broken)?) }
    catch(issue) { println(issue.code) }
    try { missing = Child(Decode("{}")?)? println(json.encode(missing)?) }
    catch(issue) { println(issue.code) }
    try { empty = First(Decode("[]")?)? println(json.encode(empty)?) }
    catch(issue) { println(issue.code) }
    nothing = Decode("null")?
    println(json.encode(nothing)?)
    Exercise(false)?
    return ok(null)
}
'''
ROOT = b'{"aliases":{"word":"int"},"functions":[{"name":"Ku"}]}\n'
OK = ROOT + b'Ku\n!\n'
EXPECTED = OK + ROOT + b'later\ndocument\nparse_error\nmissing_key\nindex_out_of_bounds\nnull\n' + OK
STABLE = r'''fn Existing(&row:KuValue):str! { return json.encode(row) }
fn Take(row:KuValue):str! { return ok(row["name"]?.as_str()?) }
fn Scalar(n:int):int! { return ok(n + 1) }
'''
BAD = {
    'Leak': ('fn Leak(&row:KuValue):KuValue! { return ok(row) }', 'linked_result_return'),
    'BorrowChild': ('fn BorrowChild(&row:KuValue):KuValue! { return ok(row["functions"]?) }',
                    'unsupported_linked_try|<source>|expected an owned JSON receiver|'),
    'Twice': ('fn Twice(row:KuValue):KuValue! { other = Pass(row)? return ok(row) }',
              'unavailable_linked_binding'),
    'BorrowMove': ('fn BorrowMove(&row:KuValue):KuValue! { return Pass(row) }', 'linked_argument_type'),
    'Wrong': ('fn Wrong(n:int):KuValue! { return ok(n) }', 'linked_result_return'),
    'WrongTail': ('fn WrongTail(raw:str):int! { return json.decode(raw) }', 'linked_tail_result'),
}

# This is compiled in the *same translation unit as the actual emitted Ku
# function*. A synthetic wrapper returning the same data would not exercise
# the production drop ledger. A successful move must be allocation-free.
PASS = r'''
int main(void) {
    KuLJResult_kuvalue src = ku_lj_json_parse(literal("{\"payload\":[null,{},\"owned\"]}"));
    assert(src.ok && src.value.tag == KU_LJ_OBJECT && live > 0);
    KuLJObject *identity = src.value.as.o;
    size_t baseline = live;
    attempts = 0;
    @RESULT@ out = @CALL@(src.value);
    src.value = (KuLJValue){0};
    assert(out.ok && out.value.tag == KU_LJ_OBJECT && out.value.as.o == identity);
    assert(attempts == 0 && live == baseline);
    ku_lj_value_drop(&out.value);
    assert(live == 0);
    return 0;
}
'''

# Parent ownership is consumed on success, lookup error and copy failure.
# Only the independent subtree may remain after the generated function exits.
CHILD = r'''
static size_t deliver(size_t at) {
    KuLJResult_kuvalue src = ku_lj_json_parse(literal(
        "{\"functions\":[{\"name\":\"accept\",\"args\":[\"arg1\",null,{\"v\":9}]}],\"unused\":[1,2]}"));
    assert(src.ok && live > 0);
    attempts = 0;
    deny_at = at;
    @RESULT@ out = @CALL@(src.value);
    src.value = (KuLJValue){0};
    deny_at = 0;
    size_t used = attempts;
    if (at == 0) {
        assert(out.ok && out.value.tag == KU_LJ_ARRAY && used > 3);
        KuLJResult_kuvalue copy = ku_lj_value_index_result(out.value, 0);
        assert(copy.ok && copy.value.tag == KU_LJ_OBJECT);
        ku_lj_value_drop(&copy.value);
        ku_lj_value_drop(&out.value);
    } else {
        assert(!out.ok && out.value.tag == KU_LJ_NULL && used >= at);
        check_oom(&out.error);
    }
    assert(live == 0);
    return used;
}
int main(void) {
    size_t total = deliver(0);
    for (size_t n = 1; n <= total; ++n) {
        (void)deliver(n);
        assert(deliver(0) == total);
    }
    KuLJResult_kuvalue empty = ku_lj_json_parse(literal("{}"));
    assert(empty.ok);
    @RESULT@ failed = @CALL@(empty.value);
    empty.value = (KuLJValue){0};
    assert(!failed.ok && failed.value.tag == KU_LJ_NULL);
    error_is(&failed.error, "object", "missing_key", "missing object key: functions");
    assert(live == 0);
    return 0;
}
'''


def unit(plan, code, name):
    doc = json.loads(plan)
    export = doc['export']
    sig = export['signature']
    result = sig['result']
    if doc['mode'] != 'linked-null' or export['source_name'] != name or sig['returns_result'] is not True:
        raise AssertionError((name, 'wrong checked unit', export))
    if (result['kind'], result['source_name'], result['passing'], result['node'], result['source_path']) != (
            'Builtin', 'KuValue', 'value', 0, None):
        raise AssertionError((name, 'wrong result identity', result))
    carrier = result['c_type']
    symbol = export['symbol']
    for ident in (carrier, symbol):
        if not re.fullmatch('[A-Za-z_][A-Za-z0-9_]*', ident):
            raise AssertionError(('bad ABI name', ident))
    if b'#include "linked_json.h"' not in code or carrier.encode() not in code:
        raise AssertionError((name, 'missing checked carrier/header'))
    if name == 'Keep' and b'ku_lj_value_drop(&a0)' in code:
        raise AssertionError('dropped borrowed owner')
    return carrier, symbol


def verify_memory(root, args, name, plan, code):
    fixture = Path(__file__).with_name('verify_json_index.c')
    if not fixture.is_file():
        fixture = Path(verify_finally_call.__file__).with_name('verify_json_index.c')
    text = fixture.read_text(encoding='utf-8')
    # The real emitted source supplies all type declarations and includes
    # linked_json.h. Reuse the allocation instrumentation only, never a second
    # copy of the runtime. Check result fields independently of ABI spelling.
    prefix = text[:text.index('typedef struct { uint8_t *ptr;')]
    prefix += text[text.index('static size_t attempts, deny_at, live;'):text.index('#include "linked_json.h"')]
    stop = 'static void bounds(' if name == 'Child' else 'static void error_is('
    suffix = text[text.index('#undef malloc'):text.index(stop)]
    carrier, symbol = unit(plan, code, name)
    main = (CHILD if name == 'Child' else PASS).replace('@RESULT@', carrier).replace('@CALL@', symbol)
    source = root/(name+'.c')
    source.write_bytes(prefix.encode() + code + b'\n' + (suffix+main).encode())
    flags = ['-std=c11','-O2','-pedantic-errors','-Wall','-Wextra','-Werror']
    runtime = args.stage/'bootstrap/stage5/runtime'
    for mode in ('strict','asan') if args.sanitize else ('strict',):
        opts = [] if mode == 'strict' else ['-fsanitize=address,undefined','-fno-sanitize-recover=all']
        out = root/(name+'-'+mode)
        run(root,args.cc,*flags,*opts,'-I',runtime,source,'-o',out)
        run(root,out,seconds=10)


def driver_probe(root,args,tool):
    # Only compile the Ku declarations and inspect their plan. Never execute
    # the launcher or invoke Clang on anyone's application headers.
    directory = root/'actual-driver'
    directory.mkdir()
    shutil.copytree(args.driver/'src',directory/'src')
    for item in ('ku.mod','ku.lock'):
        shutil.copyfile(args.driver/item,directory/item)
    graph=run(directory,args.stage/'bin/ku-graph','src/interop_types.ku')
    (directory/'modules.txt').write_bytes(graph)
    emit(directory,args.previous,'ReadNative','linked_dependency_result')
    plan,_ = emit(directory,tool,'ReadNative')
    dependencies=json.loads(plan)['dependencies']
    matches=[d for d in dependencies if d['source_name']=='declarations']
    if len(matches)!=1 or not matches[0]['signature']['returns_result'] or matches[0]['signature']['result']['source_name']!='KuValue':
        raise AssertionError(('missing declaration dependency', matches))


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('stage',type=Path)
    p.add_argument('--ku',type=Path,required=True)
    p.add_argument('--previous',type=Path,required=True)
    p.add_argument('--cc',default='clang')
    p.add_argument('--sanitize',action='store_true')
    p.add_argument('--driver',type=Path,help='also probe exact loader-project/bootstrap/stage5/driver sources')
    args=p.parse_args()
    for key in ('previous','stage','ku','driver'):
        if getattr(args,key) is not None:
            setattr(args,key,getattr(args,key).resolve(strict=True))
    tool=args.stage/'bin/ku-bootstrap'
    with TemporaryDirectory(prefix='ku-checked-json-result-') as folder:
        root=Path(folder)
        src=root/'main.ku'
        (root/'modules.txt').write_bytes(b'main.ku\n')
        src.write_text(STABLE,encoding='utf-8')
        for name in ('Existing','Take','Scalar'):
            if emit(root,tool,name)!=emit(root,args.previous,name):
                raise AssertionError((name,'unrelated plan or generated C changed'))
        src.write_text(PROGRAM,encoding='utf-8')
        emit(root,args.previous,'Exercise','linked_dependency_result')
        results={}
        for name in ('Declarations','Forward','Decode','Pass','Child','Relay','First','Keep'):
            results[name]=emit(root,tool,name)
            unit(*results[name],name)
        emit(root,tool,'Exercise')
        diagnostics = dict(Leak='E0915', BorrowChild='E0917', Twice='E0901',
                           BorrowMove='E0915', Wrong='E0301', WrongTail='E0301')
        for name,(source,reason) in BAD.items():
            src.write_text(PROGRAM+'\n'+source+'\n',encoding='utf-8')
            emit(root,tool,name,reason)
            run(root, args.ku, 'check', 'main.ku', rejected=diagnostics[name])
        for name in ('Pass','Child'):
            verify_memory(root,args,name,*results[name])
        binaries(root,args,PROGRAM,EXPECTED)
        if args.driver:
            driver_probe(root,args,tool)
        print('JSON checked owner/result, cloned child, tail and nested return, error cleanup, '
              'borrow/move rejection, generated-unit allocation failpoints and recovery passed')


if __name__=='__main__':
    main()
