"""Compile the original mutable-object programs unchanged and compare relocated binaries."""
import argparse
from pathlib import Path
import subprocess
import tempfile


def original(sources, name):
    text = (sources / 'tests/native_run_test.rs').read_bytes()
    marker = ('fn native_dynamic_object_store_' + name + '()').encode()
    if text.count(marker) != 1:
        raise ValueError(f'missing original fixture {name}')
    _, start, tail = text.split(marker)[1].partition(b'r#"')
    value, end, _ = tail.partition(b'"#,')
    if not start or not end or b'fn main()' not in value:
        raise ValueError(f'changed Rust fixture wrapper {name}')
    return value


def checked(body):
    return ('fn main():null!{' + body + ' return ok(null)}\n').encode()


def runtime(body):
    return b'import "std.cli"\n' + checked('a=cli.args()? key=a[0].clone() ' + body)


def terminal(body):
    return b'import "std.cli"\nfn main():null!{a=cli.args()? key=a[0].clone() o={} o[key]="x" ' + body.encode() + b'}\n'


def taken(body, extra=''):
    return extra.encode() + checked('o={seed:0} o["added"]={n:7,key:"n",nested:{label:"中文"},payload:[5,6]} v=o["added"]? ' + body)


def partial(body, extra=''):
    head = 'struct Inner { value:KuValue, right:str }\nstruct Outer { left:Inner, count:int }\n'
    return (head + extra).encode() + checked('o={seed:0} o["added"]=7 v=o["added"]? r=Outer{left:Inner{value:v,right:"ok"},count:2} ' + body)


def cases(sources):
    # The reference scalar C printer cannot display a Result directly.
    # Envelope examples also run in the interpreter, with an exact stdout check.
    yield 'envelope-result-value', taken('r=v.take("n") println(r)'), [((), b'Ok(7)\n')]
    yield 'envelope-result-field', taken('r=v.take("nested") println(r)'), [((), b'Ok({ label: \xe4\xb8\xad\xe6\x96\x87 })\n')]
    yield 'envelope-error-text', taken('r=v.take("oops") println(r)'), [((), b'Err({ code: missing_key, domain: object, message: missing object key: oops })\n')]
    yield 'envelope-error-take', taken('r=v.take("n")? x=r.take("oops") println(x)'), [((), b'Err({ code: type_unsupported, domain: object, message: expected object value })\n')]
    yield 'envelope-wrong-scalar', taken('r=v.take("n")? z=r.as_str() println(z)'), [((), b'Err({ code: type_mismatch, domain: value, message: expected str value, got int })\n')]
    yield 'access-value-index', taken('r=v.take("nested")? println(r["label"]?)'), [((), b'\xe4\xb8\xad\xe6\x96\x87\n')]
    yield 'access-result-cloned', taken('r=v.take("n") a=r.clone() println(a?)'), [((), b'7\n')]
    yield 'access-value-take', taken('r=v.take("payload")? println(r[0]?)'), [((), b'5\n')]
    yield 'access-as-error', taken('r=v.take("n")? s=r.as_str()? println(s)'), [((), b'')]
    yield 'take-leaf', taken('d=v.take("n")? println(d.as_int()?)'), [((), b'7\n')]
    yield 'take-chain', taken('d=v.take("nested")? label=d.take("label")? println(label.as_str()?)'), [((), b'\xe4\xb8\xad\xe6\x96\x87\n')]
    yield 'take-key', taken('k="n" z=v.take(k)? println(z.as_int()?) println(k)'), [((), b'7\nn\n')]
    yield 'take-clone', taken('a=v.clone().take("n")? b=v.take("n")? println(a.as_int()?) println(b.as_int()?)'), [((), b'7\n7\n')]
    yield 'take-nested-array', taken('println(v.take("payload")?[1]?.as_int()?)'), [((), b'6\n')]
    yield 'take-tag', taken('d=v.take("n")? println(d.take("next")?)'), [((), b'')]
    yield 'take-owner', taken('r=Wrap{inner:v} d=r.inner.take("n")? println(d.as_int()?)', 'struct Wrap{inner:KuValue}\n'), [((), b'7\n')]
    yield 'take-missing', taken('d=v.take("absent")? println(d)'), [((), b'')]
    yield 'take-result', taken('r=v.take("n") d=r? println(d.as_int()?)'), [((), b'7\n')]
    yield 'convert-cloned', taken('r=Wrap{inner:o.get_or("seed",0)} println(r.inner.clone().as_int()?) println(r.inner.clone().as_int()?)', 'struct Wrap{inner:KuValue}\n'), [((), b'0\n0\n')]
    yield 'partial-sibling', partial('println(r.left.value.as_int()?) println(r.left.right) println(r.count)'), [((), b'7\nok\n2\n')]
    yield 'partial-branch-sibling', partial('if(true){println(r.left.value.as_int()?)} println(r.left.right)'), [((), b'7\nok\n')]
    yield 'partial-reinit', partial('println(r.left.value.as_int()?) r.left.value=o["seed"]? println(r.left.value.as_int()?)'), [((), b'7\n0\n')]
    yield 'partial-temp', partial('println(r.left.value.clone().as_int()?) println(r.left.value.as_int()?)'), [((), b'7\n7\n')]
    yield 'partial-take-owner', partial('q=r.left.value println(q.as_int()?) println(r.left.right)'), [((), b'7\nok\n')]
    yield 'partial-assign', partial('println(r.left.value.as_int()?) r.left.right="z" println(r.left.right)'), [((), b'7\nz\n')]
    yield 'partial-body', partial('println(r.left.value.as_int()?) g=fn():int{return r.count} println(g())'), [((), b'7\n2\n')]
    yield 'partial-user-object', partial('other={n:o["added"]?} println(other.n.as_int()?)'), [((), b'7\n')]
    yield 'projected-narrowed', checked('o={n:1} o["added"]=7 x:int|null=o.n if(x!=null){println(x!=null) println(null==x) println(x==1)}'), [((), b'true\nfalse\ntrue\n')]
    yield 'projected-getter-borrow', checked('o={n:1} o["added"]=7 v=o["added"]? println(v==7) println(v.as_int()?)'), [((), b'true\n7\n')]
    yield 'projected-get-after-clone', checked('o={n:1} o["added"]=7 v=o["added"]? println(v.clone().as_int()?) println(v.as_int()?)'), [((), b'7\n7\n')]
    yield 'projected-get-compare', checked('o={n:1} o["added"]=7 v=o["added"]? println(v=="7") println(v==7)'), [((), b'false\ntrue\n')]
    yield 'projected-borrowed-cloned', 'fn read(&x:KuValue):int! {return ok(x.clone().as_int()?)}\nfn main():null!{o={n:1} o["added"]=7 v=o["added"]? println(read(v)?) return ok(null)}\n'.encode(), [((), b'7\n')]
    yield 'projected-rebind', checked('o={n:1} o["added"]=7 v=o["added"]? println(v.as_int()?) v=o["n"]? println(v.as_int()?)'), [((), b'7\n1\n')]
    yield 'projected-free-compare', checked('o={n:1} o["added"]=7 o["added"]="7" v=o["added"]? println(7==v) println(v.as_str()?)'), [((), b'false\n7\n')]
    # Dynamic defaults consume their source on hits as well as misses.
    for name, body, output in [
        ('runtime-fallback-number', 'o={} o[key]=7 v=o.get_or(key,0) println(o.get_or("fallback",v).as_int()?)', b'7\n'),
        ('runtime-fallback-text', 'o={} o[key]=a[1].clone() v=o[key]? saved=o.get_or("fallback",v) o[key]="after" println(saved.as_str()?)', b'before\n'),
        ('runtime-mixed-fallback-hit', 'o={n:1} o[key]=a[1].clone() v=o[key]? saved=o.get_or("n",v) o[key]="after" println(saved)', b'1\n'),
        ('runtime-fallback-nested', 'o={n:1} o[key]=4 println(o.get_or("fallback",o.get_or(key,1)).as_int()?)', b'4\n'),
        ('runtime-fallback-string-copy', 'o={} o[key]=a[1].clone() v=o[key]? s=o.get_or("fallback",v.clone()) o[key]="after" println(v.as_str()?) println(s.as_str()?)', b'before\nbefore\n'),
        ('runtime-fallback-write-key', 'o={} o[key]=7 v=o[key]? o[key]=o.get_or("none",v) println(o[key]?)', b'7\n'),
        ('runtime-fallback-fill-owner', 'o={} o[key]=a[1].clone() v=o[key]? v=o.get_or("other",v) o[key]="after" println(v.as_str()?)', b'before\n'),
        ('runtime-fallback-compare-tags', 'o={} o[key]=7 println(o.get_or(key,0)=="7") println("7"!=o[key]?)', b'false\ntrue\n'),
        ('runtime-fallback-compare-text', 'o={} o[key]=a[1].clone() println(o.get_or(key,"")!=7) println(7==o[key]?)', b'true\nfalse\n'),
        ('runtime-mixed-fallback-compare-bool', 'o={n:1} o[key]=a[1].clone() println(o[key]?==true) println(false!=o["n"]?)', b'false\ntrue\n'),
        ('runtime-fallback-null-compared', 'o={} o[key]=7 println(o[key]?==null)', b'false\n'),
        ('runtime-fallback-compare-move', 'o={} o[key]=a[1].clone() v=o[key]? println(v=="before") println(v.as_str()?)', b'true\nbefore\n'),
        ('runtime-fallback-compare-error', 'o={} o[key]=7 println(o["missing"]?=="7")', b''),
        ('runtime-fallback-nested-hit', 'o={} o[key]=7 println(o.get_or(key,o["missing"]?))', b''),
    ]:
        yield name, runtime(body), [(('added', 'before'), output)]
    for name, body in [
        ('runtime-fail-clone', 'fail a[0].clone()'),
        ('runtime-fail-item', 'for item in a {fail item} return ok(null)'),
        ('runtime-fail-fallback', 'v=o[key]? fail o.get_or("other",v.as_str()?).as_str()?'),
        ('runtime-fail-branch', 'v=o[key]? if (key=="error") {fail v.as_str()?} println(v.as_str()?) return ok(null)'),
        ('runtime-fail-name', 'msg="named" if (key=="error") {fail msg} println(msg) return ok(null)'),
    ]:
        yield name, terminal(body), [(('error',), b'')]
    yield 'runtime-fail-continue', terminal(
        'v=o[key]? if (key=="error") {fail v.as_str()?} println(v.as_str()?) return ok(null)'), [(('continue',), b'x\n')]
    for name, output in [
        ('bracket_and_dot_are_owned_and_readable', b'dot\n3\n'),
        ('replaces_owned_string_object_and_nested_array', b'new value\nafter value\n5\n'),
        ('evaluates_rhs_before_key_once', b'RK\n1\n1\nvalue\n'),
    ]:
        yield name, original(sources, name), [((), output)]
    for name, body, output in [
        ('plain', 'o={n:1} o["s"]=2 println(o["s"]) println(o["s"]?)', '2\n2'),
        ('extend', 'o={n:1} k="s" o[k]=2 println(o[k]?.as_int()?) println(k)', '2\ns'),
        ('sorted', 'a={n:1} b=a.clone() a["a"]=2 println(a) println(b)', '{ a: 2, n: 1 }\n{ n: 1 }'),
        ('nested', 'o={p:{n:1}} o["p"]["s"]=3 println(o.p["s"]?.as_int()?)', '3'),
        ('replace', 'o={n:1} o["s"]=2 o["s"]="换" println(o["s"]?.as_str()?)', '换'),
        ('empty-key', 'o={n:1} o[""]=2 println(o[""]?.as_int()?)', '2'),
        ('restore-declared', 'o={n:1} o["n"]="s" o.n=2 println(o.n)', '2'),
        ('fallback', 'o={n:1} o["x"]=3 println(o.get_or("x",0).as_int()?) println(o.get_or("y",8))', '3\n8'),
    ]:
        yield name, checked(body), [((), (output + '\n').encode())]
    yield 'effectful-key', checked('k=()=>{println("K") return "x"} r=()=>{println("R") return 2} '
                                   'o={n:1} o["bad"][k()]=r()'), [((), b'R\n')]
    yield 'no-intermediate', checked('o={n:1} o["bad"]["s"]=2'), [((), b'')]
    yield 'missing-read', checked('o={n:1} println(o["缺"]?.as_int()?)'), [((), b'')]
    yield 'runtime-constant-move', runtime('OBJ={n:1} o=OBJ o[key]=2 println(o[key]?)'), [
        (('new',), b'2\n'), (('n',), b'2\n')]
    yield 'runtime-constant-copy', runtime('OBJ={n:1} o=OBJ.clone() o[key]=2 println(o[key]?) println(OBJ.n)'), [
        (('new',), b'2\n1\n'), (('n',), b'2\n1\n')]
    yield 'runtime-int', runtime('o={n:1} o[key]=2 println(o["n"]?.as_int()?) println(o[key]?.as_int()?)'), [
        (('其他 🙂',), b'1\n2\n'), (('n',), b'2\n2\n'), (('',), b'1\n2\n')]
    yield 'runtime-str', runtime('v=a[1].clone() o={n:v} saved=o.clone() o[key]="new" '
                                 'println(o["n"]?.as_str()?) println(saved["n"]?.as_str()?)'), [
        (('n', 'old'), b'new\nold\n'), (('other', '行'), '行\n行\n'.encode())]

    yield 'runtime-dot', runtime('o={s:"a"} o[key]="b" saved=o.clone() o.s="c" '
                                  'println(saved.s) println(o.s)'), [
        (('s',), b'b\nc\n'), (('added',), b'a\nc\n')]
    for name, expr in [('snapshot', 'saved.s'), ('clone', 'saved.s.clone()')]:
        yield 'runtime-field-' + name, runtime('o={s:"a"} o[key]="b" saved=o.clone() v=' + expr +
                                               ' saved.s="c" println(v) println(saved.s)'), [
            (('s',), b'b\nc\n'), (('added',), b'a\nc\n')]
    yield 'runtime-mixed-snapshot', runtime('o={s:"a",i:3} o[key]="b" v=o.s o.s="c" println(v)'), [
        (('s',), b'b\n'), (('new',), b'a\n')]
    yield 'runtime-field-self', runtime('o={s:"a"} o[key]="b" o.s=o.s println(o.s)'), [
        (('s',), b'b\n'), (('new',), b'a\n')]
    yield 'runtime-field-error', runtime('o={s:"a"} o[key]="b" fail o.s').replace(
        b' return ok(null)', b''), [(('s',), b'')]
    yield 'runtime-dot-int', runtime('o={n:1} o[key]=4 println(o.n+1)'), [
        (('n',), b'5\n'), (('x',), b'2\n')]
    yield 'runtime-mixed-dot', runtime('o={n:1} o[key]="b" println(o.n)'), [
        (('n',), b'b\n'), (('added',), b'1\n')]
    yield 'runtime-mixed', runtime('o={n:1} o[key]="hello" println(o[key]?.as_str()?) '
                                    'println(o.get_or("n",0))'), [
        (('其他 🙂',), b'hello\n1\n'), (('n',), b'hello\nhello\n'), (('',), b'hello\n1\n')]
    yield 'runtime-mixed-clone', runtime('o={} o[key]=3 o["s"]="yes" saved=o.clone() o[key]=4 '
                                          'println(o[key]?.as_int()?) println(saved["s"]?.as_str()?)'), [
        (('s',), b'4\nyes\n'), (('k',), b'4\nyes\n')]
    yield 'runtime-mixed-owner', runtime('o={} o[key]=4 o["s"]="v" v=o[key]? o[key]="text" '
                                          'o["v"]=v println(o["v"]?.as_int()?)'), [(('k',), b'4\n')]
    yield 'runtime-text-owner', runtime('o={n:1} v=a[1].clone() o[key]=v p=o[key]? '
                                         'o[key]=0 o["t"]=p println(o["t"]?.as_str()?)'), [
        (('n', '界'), '界\n'.encode()), (('k', ''), b'\n')]
    yield 'runtime-mixed-wrong', runtime('o={} o[key]=3 o["t"]="s" println(o[key]?.as_str()?)'), [
        (('a',), b'')]
    yield 'runtime-mixed-many', runtime('o={n:1,s:"abc"} o[key]="new" v=o["n"]? '
                                         'println(v==1) println(o["s"]?.as_str()?)'), [
        (('s',), b'true\nnew\n'), (('n',), b'false\nabc\n')]
    yield 'runtime-literal', checked('o={} o["s"]="two" o["i"]=2 println(o["s"]?) println(o["i"]?)'), [
        ((), b'two\n2\n')]


    yield 'runtime-mixed-restore', runtime('o={n:1} o[key]="s" o.n=2 println(o.n+1)'), [
        (('n',), b'3\n'), (('other',), b'3\n')]
    yield 'runtime-mixed-reorder', runtime('o={n:1,s:"old"} o[key]=3 o={s:"new",n:2} println(o.s) println(o.n)'), [
        (('n',), b'new\n2\n'), (('s',), b'new\n2\n')]
    yield 'runtime-mixed-projection', runtime('o={n:1} o[key]="s" println(o.n+1)'), [
        (('n',), b'')]
    yield 'runtime-mixed-number', runtime('o={n:1} o[key]="s" println(o.n+1)'), [
        (('other',), b'2\n')]
    yield 'runtime-mixed-unwrap', runtime('o={n:1} o[key]="n" v=o[key]? w=v.as_str()? println(w)'), [
        (('n',), b'n\n'), (('other',), b'n\n')]


RUNTIME_ERRORS = {
    'access-as-error': b'expected str value, got int\n',
    'take-tag': b'expected object value\n',
    'take-missing': b'missing object key: absent\n',
    'runtime-fallback-compare-error': b'missing object key: missing\n',
    'runtime-fallback-nested-hit': b'missing object key: missing\n',
    'runtime-fail-clone': b'error\n',
    'runtime-fail-item': b'error\n',
    'runtime-fail-fallback': b'x\n',
    'runtime-fail-branch': b'x\n',
    'runtime-fail-name': b'named\n',
    'runtime-field-error': b'b\n',
    'runtime-mixed-projection': b'object field does not match its checked type\n',
    'runtime-mixed-wrong': b'expected str value\n',
    'effectful-key': b'object has no key\n',
    'no-intermediate': b'missing object field or invalid field receiver\n',
    'missing-read': 'missing object key: 缺\n'.encode(),
}


REJECT = {
    'forbidden-result-index': taken('r=v.take("nested") println(r["label"]?)'),
    'forbidden-index-set': taken('v["n"]=8'),
    'forbidden-direct': taken('r=v["n"] println(r)'),
    'forbidden-unpack': taken('{n}=v println(n)'),
    'opaque-array-try': taken('r=v.take("payload")? println(r.try_get(1)?)'),
    'opaque-dynamic-dot': taken('println(v.n)'),
    'opaque-dynamic-dot-set': taken('r=v.take("nested")? r.label="non"'),
    'opaque-result-array-len': taken('r=v.take("payload") println(r.len())'),
    'opaque-result-dot': taken('r=v.take("nested") println(r.label)'),
    'opaque-result-dot-set': taken('r=v.take("nested") r.label="non"'),
    'opaque-result-get': taken('r=v.take("nested") println(r.get_or("label","").as_str()?)'),
    'opaque-unwrapped-dot': taken('r=v.take("nested")? println(r.label)'),
    'opaque-value-array-len': taken('r=v.take("payload")? println(r.len())'),
    'opaque-value-get': taken('println(v.get_or("n",1).as_int()?)'),
    'take-twice': taken('a=v.take("n")? b=v.take("n")? println(a) println(b)'),
    'take-key-reborrow': taken('println(v.take(v["key"]?.as_str()?)?)'),
    'take-after': taken('d=v.take("n")? println(v) println(d)'),
    'take-borrow': taken('println(read(v)?)', 'fn read(&b:KuValue):int!{d=b.take("n")? return ok(d.as_int()?)}\n'),
    'take-result-reuse': taken('r=v.take("n") d=r? println(d.as_int()?) a=r? println(a)'),
    'take-owned-move': taken('r=Wrap{inner:v} d=r.inner.take("n")? println(d) println(r.inner)', 'struct Wrap{inner:KuValue}\n'),
    'convert-owner': taken('r=Wrap{inner:o.get_or("seed",0)} println(r.inner.as_int()?) println(r.inner.as_int()?)', 'struct Wrap{inner:KuValue}\n'),
    'partial-reuse': partial('println(r.left.value.as_int()?) println(r.left.value)'),
    'partial-parent': partial('println(r.left.value.as_int()?) x=r.left.clone() println(x.right)'),
    'partial-root': partial('println(r.left.value.as_int()?) z=r.clone() println(z.count)'),
    'partial-branch': partial('if(true){println(r.left.value.as_int()?)} println(r.left.value)'),
    'partial-borrow': partial('println(use(r)?)', 'fn use(&b:Outer):int! {return ok(b.left.value.as_int()?)}\n'),
    'partial-idx': partial('vs=[o["added"]?] println(vs[0].as_int()?)'),
    'projected-typed-alias': checked('o={n:1} o["added"]=7 x:int|null=o.n if(x!=null){y=x println(y!=null)}'),
    'projected-typed-field': checked('o={n:1} o["added"]=7 println(o.n==null)'),
    'projected-typed-narrow': checked('o={n:1} o["added"]=7 x:int|null=o.n if(x!=null){println(x=="one")}'),
    'projected-inner-move': checked('o={n:1} o["added"]=7 v=o["added"]? p=v println(p.as_int()?) println(v)'),
    'projected-same-twice': checked('o={n:1} o["added"]=7 v=o["added"]? println(v.as_int()?) println(v.as_int()?)'),
    'projected-get-owner': checked('o={n:1} o["added"]=7 v=o.get_or("added",0) println(v.as_int()?) println(v)'),
    'projected-get-default': checked('o={n:1} o["added"]=7 v=o["added"]? println(o.get_or("added",v)) println(v)'),
    'projected-typed-cross': checked('o={n:1} o["added"]=7 println(o["added"]?) println(7=="7")'),
    'projected-wrong-null': checked('o={n:1} o["added"]=7 println(o["added"]?) println(7==null)'),
    'projected-moved-str': checked('o={n:1} o["added"]=7 o["added"]="hello" v=o["added"]? println(v.as_str()?) println(v)'),
    'projected-borrowed': 'fn read(&x:KuValue):int! {return ok(x.as_int()?)}\nfn main():null!{o={n:1} o["added"]=7 v=o["added"]? println(read(v)?) return ok(null)}\n'.encode(),
    'projected-typed-int-float': checked('o={n:1} o["added"]=7 println(o["added"]?) println(7==7.0)'),
    'projected-consumed-branch': checked('o={n:1} o["added"]=7 v=o["added"]? if (true) { println(v.as_int()?) } println(v)'),
    'fallback-compare-typed': runtime('o={} o[key]=7 println(o[key]?) println(7=="7")'),
    'fallback-compare-unwrap': runtime('o={} o[key]=7 println(o[key]?.as_int()?=="7")'),
    'fallback-consume': runtime('o={} o[key]=7 v=o[key]? println(o.get_or(key,v)) println(v)'),
    'fallback-double-default': runtime('o={} o[key]=7 v=o[key]? println(o.get_or(key,v)) println(o.get_or("none",v))'),
    'fallback-dynamic-default-key': runtime('o={n:1} o[key]=a[1].clone() v=o[key]? println(o.get_or(v.as_str()?,v))'),
    'fallback-array-default': runtime('o={} o[key]="x" println(o.get_or("none",a[1]))'),
    'fallback-args-move': runtime('o={} o[key]=a[1] println(o[key]?)'),
    'fail-index': terminal('fail a[0]'),
    'fail-consumed': terminal('v=o[key]? fail o.get_or(v.as_str()?,v.as_str()?).as_str()?'),
    'fail-nested-consumed': terminal('v=o[key]? if (key=="error") {fail o.get_or(v.as_str()?,v.as_str()?).as_str()?} return ok(null)'),
    'array-element-move': runtime('o={s:"a"} o[key]="b" v=a[0] println(v)'),
    'constant-runtime': runtime('OBJ={n:1} OBJ[key]=2 println(OBJ[key]?)'),
    'constant-dot': runtime('OBJ={n:1} OBJ.n=2 println(OBJ[key]?)'),
    'constant-mixed': runtime('OBJ2_={n:1,s:"x"} OBJ2_[key]="abc" println(OBJ2_[key]?)'),
    'constant-fixed': checked('OBJ={n:1} OBJ["x"]=2 println(OBJ["x"]?)'),
    'rebind-type': runtime('o={n:1} o[key]=2 o={n:"s"} println(o.n)'),
    'rebind-key': runtime('o={n:1} o[key]=2 o={x:2} println(o.x)'),
    'rebind-alias': runtime('o={n:1} o[key]=2 t={n:"s"} o=t.clone() println(o.n)'),
    'rebind-empty': runtime('o={} o[key]=1 o={n:3} println(o.n)'),
    'rebind-dot': runtime('o={n:1} o[key]="text" o.n="s"'),
    'dot-runtime': runtime('o={n:1} o[key]=3 println(o.unknown)'),
    'dot-runtime-change': runtime('o={n:1} o[key]=3 o.n="s"'),
    'mixed-move': runtime('o={n:1} v=a[1].clone() o[key]=v println(v)'),
    'mixed-payload': runtime('o={n:1} o[key]="x" v=o[key]? o["a"]=v println(v)'),
    'changed-declaration': checked('o={n:1} o["n"]="s" o.n="x" println(o.n)'),
    'dot-add': checked('o={n:1} o.s=2'),
    'dot-after-add': checked('o={n:1} o["s"]=2 println(o.s)'),
    'dot-reassign': checked('o={n:1} o["s"]=2 o.s=3'),
    'bad-conversion': checked('o={n:1} o["b"]=true println(o["b"]?.as_bool()?)'),
    'cycle': checked('o={n:1} f=fn():int{return o.n} o["fn"]=f'),
    'transitive-cycle': checked('o={n:1} f=fn():int{return o.n} g=fn():int{return f()} o["fn"]=g'),
    'move-self': checked('obj={n:1} obj["self"]=obj'),
    'move-key': checked('obj={n:1} key="s"+"" obj[key]=key'),
    'move-field': runtime('s=a[1].clone() o={n:s} o[key]="new" println(s)'),
    'malformed-arrow': checked('f=()=> { return ( } o={n:1} o["a"]=f()'),
}


def run(cwd, *args, expected=0, error=None, contains=None):
    proc = subprocess.run(args, capture_output=True, stdin=subprocess.DEVNULL, cwd=cwd, timeout=60)
    if proc.returncode != expected or (not expected and proc.stderr) or (expected and not proc.stderr):
        raise AssertionError((args, proc.returncode, proc.stdout[:300], proc.stderr[:500]))
    if error is not None and proc.stderr != error:
        raise AssertionError((args, proc.stderr, error))
    if contains and contains not in proc.stderr:
        raise AssertionError((args, proc.stderr, contains))
    return proc.stdout


def verify(root, stage, ku, cc, name, source, inputs):
    entry = root / 'main.ku'
    entry.write_bytes(source)
    if inputs is None:
        if name.startswith('constant-'):
            # Older Rust checkers miss member writes to immutable bindings.
            # Use the interpreter, which enforces this rule on write-back.
            run(root, ku, 'run', entry, '--', 'new', expected=1, contains=b'immutable variable')
            run(root, stage, 'check', entry, expected=1,
                contains=b'invalid destination owner' if name == 'constant-fixed' else b'immutable object binding')
            rejected = root / 'invalid'
            run(root, stage, 'build', entry, '-o', rejected, expected=1)
            if rejected.exists():
                raise AssertionError('constant assignment linked')
            print('reject', name, flush=True)
            return
        if name.startswith(('opaque-', 'forbidden-')):
            expected, reason = {
                'forbidden-result-index': (b'cannot index KuValue!', b'cannot index a result'),
                'forbidden-index-set': (b'cannot index KuValue', b'cannot index opaque destination'),
                'forbidden-direct': (b'cannot index KuValue', b'cannot index KuValue'),
                'forbidden-unpack': (b'object destructuring expects object', b'expected object to destructure'),
            }.get(name, (b'has no fields', b'receiver has no fields'))
            run(root, ku, 'check', entry, expected=1, contains=expected)
            run(root, stage, 'check', entry, expected=1, contains=reason)
            rejected = root / 'invalid'
            run(root, stage, 'build', entry, '-o', rejected, expected=1, contains=reason)
            if rejected.exists():
                raise AssertionError('linked a field access through an opaque value')
            print('reject', name, flush=True)
            return
        if name.startswith(('projected-', 'partial-', 'take-', 'convert-')):
            if name.startswith('projected-typed-') or name == 'projected-wrong-null':
                reference, reason = b'E0301', b'incompatible scalar comparison'
            elif name in ('projected-borrowed', 'partial-borrow', 'take-borrow'):
                reference, reason = b'E0915', b'cannot move borrowed value'
            elif name == 'partial-idx':
                reference, reason = b'out of an array', b'array projection'
            elif name == 'partial-root':
                reference, reason = b'E0901', b'partial move'
            elif name in ('partial-parent', 'partial-reuse', 'partial-branch', 'take-owned-move', 'convert-owner'):
                reference, reason = b'moved field', b'moved field'
            else:
                reference, reason = b'E0901', b'use after move'
            run(root, ku, 'check', entry, expected=1, contains=reference)
            run(root, stage, 'check', entry, expected=1, contains=reason)
            rejected = root / 'invalid'
            run(root, stage, 'build', entry, '-o', rejected, expected=1, contains=reason)
            if rejected.exists():
                raise AssertionError('published invalid object conversion')
            print('reject', name, flush=True)
            return
        for compiler in [ku, stage]:
            run(root, compiler, 'check', entry, expected=1,
                contains=b'E0904' if name.endswith('cycle') else
                b'cannot move' if name == 'fail-index' else b'moved' if name.startswith('fail-') else None)
        if name.startswith(('fail-', 'fallback-')):
            rejected = root / 'invalid'
            run(root, stage, 'build', entry, '-o', rejected, expected=1)
            if rejected.exists():
                raise AssertionError('invalid error operand linked')
        print('reject', name, flush=True)
        return
    variants = ['independent', 'instrumented']
    if name == 'partial-user-object':
        # Stage0 in DEV03 rejects the method on an object projection during
        # borrowed IR validation. Keep the source and executable checks here.
        # The Stage0 native discrepancy is tracked separately.
        run(root, ku, 'check', entry)
        if run(root, ku, 'run', entry) != inputs[0][1]:
            raise AssertionError('object projection disagrees with the interpreter')
    elif name.startswith('envelope-'):
        run(root, ku, 'check', entry)
        if run(root, ku, 'run', entry) != inputs[0][1]:
            raise AssertionError('checked result disagrees with interpreter')
    elif name == 'sorted':
        # The base native compiler cannot print an entire object. Use the
        # interpreter to check the display contract, including key order.
        if run(root, ku, 'run', entry) != inputs[0][1]:
            raise AssertionError('object display disagrees with the interpreter')
    else:
        run(root, ku, 'build', entry, '--offline', '--release', '-o', root / 'reference')
        variants.insert(0, 'reference')
    run(root, stage, 'build', entry, '--cc', cc, '-o', root / 'independent')
    out = root / 'out'
    run(root, stage, 'emit-c', entry, '-o', out)
    if (out / 'include/objects.h').exists() != (name.startswith('runtime-') or name == 'missing-read'):
        raise AssertionError(f'{name} got the wrong runtime')
    if name.startswith(('runtime-mixed', 'runtime-literal', 'runtime-text-owner')):
        unit = (out / 'provider-0000/emitted.c').read_bytes()
        if b'#define KU_OB_MIXED 1' not in unit:
            raise AssertionError(f'{name} did not exercise the mixed map')
    run(root, cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
        '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', out / 'include',
        *sorted(out.glob('provider-*/unit.c')), '-o', root / 'instrumented')
    dest = root / '独立 程序'
    dest.mkdir()
    entry.unlink()
    error = RUNTIME_ERRORS.get(name)
    for variant in variants:
        program = (root / variant).rename(dest / variant)
        # Stage0 C emits only the requested tag on mismatch (ku_value_as_str).
        # The interpreter and this compiler also retain the actual tag.
        diagnostic = b'expected str value\n' if (name, variant) == ('access-as-error', 'reference') else error
        for arguments, expected in inputs:
            actual = run(dest, program, *arguments, expected=int(bool(error)), error=diagnostic)
            if actual != expected:
                raise AssertionError((name, variant, arguments, actual, expected))
    print('match', name, len(inputs), flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    parser.add_argument('--ku', required=True, type=Path)
    parser.add_argument('--sources', type=Path, default=Path(__file__).resolve().parents[4])
    parser.add_argument('--cc', default='clang')
    args = parser.parse_args()
    good = list(cases(args.sources))
    for name, source, inputs in good + [(k, v, None) for k, v in REJECT.items()]:
        with tempfile.TemporaryDirectory(prefix='ku-growth-') as tmp:
            verify(Path(tmp).resolve(), args.stage.resolve() / 'bin/ku-stage5',
                   args.ku.resolve(), args.cc, name, source, inputs)
    with tempfile.TemporaryDirectory(prefix='ku-mixed-') as tmp:
        root = Path(tmp).resolve()
        runtime = args.stage.resolve() / 'bootstrap/stage5/runtime'
        run(root, args.cc, '-std=c11', '-O2', '-pedantic-errors', '-Wall', '-Wextra', '-Werror',
            '-fsanitize=address,undefined', '-fno-sanitize-recover=all', '-I', runtime,
            Path(__file__).resolve().with_name('verify_mixed.c'), '-o', root / 'faults')
        if run(root, root / 'faults') != b'-9223372036854775808|ok\n':
            raise AssertionError('mixed output')
    print(f'PASS {len(good)} executable, {len(REJECT)} negative and mixed allocation rollback')
