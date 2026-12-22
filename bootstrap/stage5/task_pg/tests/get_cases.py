"""Query parameter ingress through the real declaration tree and Task scheduler."""
import json
from pathlib import Path


def require(test, why):
    if not test:
        raise ValueError(why)


def slots(ops):
    """Infer test harness member names from the original IR, never emit an application."""
    def op(i):return ops[i-1]
    def member(n):return op(n)['kind']=='Field' and op(n)['text']=='params'
    def has_param(i):
        row=op(i)
        return member(i) or any(has_param(j) for part in [row['args'],*row['regions']] for j in part)
    tasks=[n for n in ops if n['kind']=='AsyncFunction' and has_param(n['id'])]
    require(len(tasks)==1,'test needs exactly one request parameter handler')
    task=tasks[0]
    stores=[op(n) for n in task['regions'][0] if op(n)['kind']=='Assign']
    integer,valid,status,body=stores[:4]
    require([op(n['args'][0])['kind'] for n in stores[:4]]==['Int','Bool','Int','String'],'test scope')
    return {k:str(v['id']-1) for k,v in zip('PIVSB',(task,integer,valid,status,body))}


def change(data,ref,replacement):
    ref=ref.encode()
    require(data.count(ref)==1,('expected unique source span',ref))
    return data.replace(ref,replacement.encode(),1)


def negative_inputs():
    return [
        ('req.params.id.clone()', 'req.headers.id.clone()', 'get expected request parameters'),
        ('req.params.id.clone()', 'other.params.id.clone()', 'get variable binding mismatch'),
        ('req.params.id.clone()', 'req.params.id', 'get expected method call'),
        ('json.decode(id_text.clone())?', 'json.decode(id_text)?', 'get expected method call'),
        ('json.decode(id_text.clone())?', 'json.decode(valid.clone())?', 'get variable binding mismatch'),
        ('json.decode(id_text.clone())?', 'fake.decode(id_text.clone())?', 'get missing JSON import'),
        ('json.decode(id_text.clone())?', 'json.encode(id_text.clone())?', 'get unexpected method'),
        ('decoded.as_int()?', 'decoded.as_int()', 'get expected checked result'),
        ('decoded.as_int()?', 'decoded.as_str()?', 'get unexpected method'),
        ('decoded.as_int()?', 'id_text.as_int()?', 'get variable binding mismatch'),
        ('id >= 1 &&', 'id >= 1 ||', 'get expected short circuit'),
        ('id >= 1 &&', 'id >= true &&', 'get expected integer threshold'),
        ('id >= 1 &&', 'valid >= 1 &&', 'get variable binding mismatch'),
        ('str(id) == id_text', 'str(valid) == id_text', 'get variable binding mismatch'),
        ('str(id) == id_text', 'str(id) == missing', 'get variable binding mismatch'),
        ('str(id) == id_text', 'str(id) < id_text', 'get expected canonical text comparison'),
        ('str(id) == id_text', 'other(id) == id_text', 'get expected builtin str'),
        ('str(id) == id_text\n        } catch (err) {}',
         'str(id) == id_text\n        } catch (err) { valid = true }','get expected empty catch'),
        ('id = 0\n        valid = false', 'id = 0\n        valid = 0', 'get expected boolean initializer'),
        ('if (valid) {\n            status = 503','if (id) {\n            status = 503','get variable binding mismatch'),
        ('id_text = req.params.id.clone()', 'valid = req.params.id.clone()', 'get conversion binding mismatch'),
        ('valid = id >= 1', 'valid = id >= 1\n            valid = id >= 1', 'get unsupported conversion sequence'),
        ('read_task(req: HttpRequest)', 'read_task(req: str)', 'get expected HTTP handler types'),
    ]


def variant(source):
    # Preserve the number and scope of the original PG query statements in
    # this alternate AST. The C test reuses the proven identical block prefix.
    alt=change(source,'req.params.id.clone()','req.params.slug.clone()')
    alt=change(alt,'id >= 1 && str(id) == id_text','id > 6 && id_text == str(id)')
    alt=change(alt,'status = 400\n        body = "{\\"error\\":\\"invalid_id\\"}"',
               'status = 422\n        body = "bad"')
    alt=change(alt,'if (valid) {\n            status = 503\n            body = "{\\"error\\":\\"database_error\\"}"',
               'if (valid) {\n            status = 502\n            body = "busy"')
    alt=change(alt,'{id}", read_task','{slug}", read_task')
    return alt.replace(b'id_text',b'raw_route')


def check(root, source, prefix, emit, compile_run):
    def emit_tree(data):
        code = emit(data)
        ops = [json.loads(line) for line in (root / "declared.ir").read_bytes().splitlines()]
        require(code.startswith(prefix), "changed block generator")
        return code, slots(ops)

    first, fields = emit_tree(source)
    alt, other = emit_tree(variant(source))
    require(fields == other and alt != first, "alternate fields")
    for old, new, reason in negative_inputs():
        emit(change(source, old, new), reason)
    require(emit(source) == first, "post-error generation changed")
    (root / "alternate.inc").write_bytes(alt[len(prefix):])
    test = Path(__file__).with_name("get.c.in").read_text()
    for key, value in fields.items():
        require("@" + key + "@" in test, key)
        test = test.replace("@" + key + "@", value)
    require("@" not in test, "unknown field")
    compile_run(first, test.encode())
    print("pass GET", len(negative_inputs()), "rejected, parameter variants, quota, cancellation, handoff")
