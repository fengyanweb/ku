"""Assemble optional async HTTP/PG SDK headers once, never read an application.
Input text comes from the released Stage5 headers, signed-off Task templates and
locked C backend libraries only. No Rust compiler, launcher or C emitter is run.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re

HERE=Path(__file__).resolve().parent
LOCK='4f7a20de377a4c1f0f2fa59ee5bbb920a2a6e9045573e6571fc0be7eed590773'
MANIFEST='7fda906d078e9aaab3cb1582201660fff852bbed17da9292b218ad3d2de60b11'
HTTP='80007bdfc9cb3631d6633f18ad151a090b6486d0fffc6cf9510a5bbed40ec4e9'
WHITESPACE='33bb59a9b4a9d31cf7766528ce31a7acc7711c2583919251f751b1223a0ecfba'
def check(ok,what):
    if not ok:raise ValueError(what)

def sha(blob):
    return hashlib.sha256(blob).hexdigest()

def read(path,expected=None):
    check(path.resolve(strict=True)==path and path.is_file() and path.stat().st_size<=(1<<23),path)
    raw=path.read_bytes()
    check((expected is None or sha(raw)==expected) and b'\0' not in raw,path)
    return raw.decode()

def once(src,k):
    check(src.count(k)==1,('template boundary drift',k[:110]))
    return src.split(k,1)

def literal(src,name):
    part=once(src,'const '+name+': &str = r#"')[1]
    raw,stop,_=part.partition('"#;')
    check(raw and stop and '"#' not in raw,('raw C fragment',name))
    return raw

def concat(src):
    """Decode just the locked, literal-only Rust concat! argument list.
    Reject unrecognised syntax rather than guessing host expressions.
    """
    output=[]
    tokens=re.compile(r'\s+|//[^\n]*|/\*(?:(?!/\*).)*?\*/|,|r#".*?"#|"(?:[^"\\]|\\.)*"',re.S)
    cursor=0
    while cursor<len(src):
        piece=tokens.match(src,cursor)
        check(piece is not None,('PG template is no longer static',src[cursor:cursor+80]))
        token=piece.group()
        cursor=piece.end()
        if token.startswith('r#"'):output.append(token[3:-2])
        elif token.startswith('"'):output.append(json.loads(token))
    check(output,'no C fragments')
    return ''.join(output)

def pg_types_and_pool(src,approval):
    text=once(src,'fn emit_pg_types(')[1]
    text=once(text,'fn ir_type_uses_http(')[0]
    chunks=re.findall(r'^ +out\.push_str\(concat!\(\n(.*?)^ +\)\);$',text,re.S|re.M)
    check(len(chunks)==4,('wrong PG templates',len(chunks)))
    declarations,query,values,pool=map(concat,chunks)
    check('typedef struct pg_conn PGconn;' in declarations and
          '#define KU_FEATURE_LIBPQ 1' in query and
          'ku_pg_value_int(' in values and 'ku_pg_client_capture_retain(' in pool,'PG binding changed')
    for name in ('pg_result','pg_client'):
        kind='KuPgResult' if name=='pg_result' else 'KuPgClient'
        result='KuResult_'+name
        declarations+=f'''
typedef struct {result} {{ bool ok; {kind} *value; KuError error; }} {result};
static {result} ku_result_move_{name}({result} *p) {{
  {result} r=*p;
  *p=({result}){{0}};
  return r;
}}
static {kind} *ku_result_take_{name}({result} *p) {{
  {kind} *v=p->value;
  p->value=NULL;
  p->ok=false;
  return v;
}}
static void ku_result_drop_{name}({result} *p) {{
  if (!p) return;
  if (p->ok) ku_drop_{name}(&p->value); else ku_error_drop(&p->error);
  *p=({result}){{0}};
}}
'''
    return declarations+'\n'+approval['c_pg_diagnostics.c'],(query+approval['c_pg_typed_runtime.c']+
        values+pool+'#define KU_TASK_PG 1\n'+approval['c_pg_async_runtime.c'])

def io(src,approval,space):
    fs=once(src,'fn emit_fs_runtime(')[1]
    def piece(name):
        raw=once(fs,'r#"static '+name)[1]
        text,stop,_=raw.partition('"#')
        check(stop and text.strip().endswith('}'),name)
        return 'static '+name+text
    return '\n'.join(('''#if defined(_WIN32)
#include <windows.h>
#include <wchar.h>
#else
#include <dirent.h>
#include <sys/stat.h>
#include <unistd.h>
#endif''',approval['c_fs_common.c'],approval['c_fs_current_directory.c'],
        piece('KuFsNativeChar* ku_fs_native_path('),approval['c_fs_read.c'],
        piece('KuResult_str ku_fs_read('),approval['c_string_unicode_base.c'],space,
        approval['c_string_unicode_trim.c']))

def prototypes(src):
    items=re.findall(r'out\.push_str\(("(?:[^"\\]|\\.)*")\);',src)
    needed=[json.loads(v) for v in items if v.startswith(('"#define KU_HTTP_HAS_TASK_NET 1',
                                                         '"static void* ku_http_task_runtime_new('))]
    check(len(needed)==2 and 'ku_http_task_execution_inactive' in needed[1],'http bridge prototypes')
    return ''.join(needed)+'static void* ku_http_async_factory(void*);\n'

def dispatcher(src):
    branch={'FIELD':'KuTaskBlockingPoolV1* blocking;',
            'PREFLIGHT':' + ku_task_blocking_fixed_bytes(task_capacity)',
            'THREADS':'return total ? 1u : 0u;','DISPOSE':'free(runtime->blocking);'}
    for key in ('INIT','FREE','METRICS'):
        branch[key]=literal(src,'BLOCKING_'+key)
    text=literal(src,'BRIDGE')
    for key,val in branch.items():
        key='@BLOCKING_'+key+'@'
        check(key in text,key)
        text=text.replace(key,val)
    net=once(src,'if task::uses_blocking_net(tasks) {')[1]
    net=net.split('out.push_str(r#"',1)[1].split('"#);',1)[0]
    check('ku_http_task_net_dispatch' in net and not re.search(r'@[A-Z_]+@',text),'incomplete bridge')
    return text+net+'\n'+read(HERE/'pg-register.h')

def assemble(headers,runtime,backend,space):
    names={}
    for line in read(HERE/'sources.sha256',LOCK).splitlines():
        h,name=line.split('  ')
        check(name==Path(name).name and name not in names,name)
        names[name]=read(backend/name,h)
    src=names['c.rs']
    packed=json.loads(read(runtime/'manifest.json',MANIFEST))
    t={name:read(runtime/name,h) for name,h in packed['files'].items()}
    check({p.name for p in runtime.iterdir()}==set(t)|{'manifest.json'},'unexpected task runtime files')
    prelude,tail=once(read(headers,HTTP),names['c_runtime_config.c'])
    check('#define KU_HTTP_RESPONSE_SYNC 1' in prelude and
          '#define KU_HTTP_RESPONSE_HAS_HEADER_MAP 1' in prelude and
          'ku_stage_http_register_plain(' in tail,'HTTP compatibility')
    original='''static unsigned int ku_http_handler_request_fields(void* invoke) {
  return 63u; /* unknown use: retain complete request */
}'''
    once(tail,original)
    tail=tail.replace(original,'static unsigned int ku_http_handler_request_fields(void*);')
    app='#define KU_HTTP_HAS_TASK_RUNTIME 1\n'+names['c_task_reactor.h']+prototypes(src)+tail
    net_start='typedef struct KuResult_bool {'
    net=net_start+once(t['network.h'],net_start)[1]
    pg_types,pg_pool=pg_types_and_pool(src,names)
    target=literal(names['c_task_blocking.rs'],'NETWORK_RUNTIME')
    transport=t['transport.h']
    once(transport,'#define KU_TASK_BLOCKING_PG 0')
    transport=transport.replace('#define KU_TASK_BLOCKING_PG 0','#define KU_TASK_BLOCKING_PG 1')
    left,right=once(transport,target)
    transport=left+names['c_task_pg_runtime.c']+target+right
    static={'http-host.h.in','http-adapter.h','kernel.h','resources.h','dispatch.h.in'}
    out={name:text for name,text in t.items() if name in static or name.endswith('.c.in')}
    check(static<=set(out),'missing task template')
    out['pg-platform.h']=prelude+'\n'+net+'\n'+io(src,names,read(space,WHITESPACE))
    out['pg-client.h']=pg_types+'\n'+names['c_database_budget.c']
    out['pg-http.h']=app
    out['pg-db.h']=pg_pool+'\n'+read(HERE/'pg-cell.h')
    out['pg-transport.h']=transport
    out['pg-capture.h']=literal(names['c_task_host.rs'],'PG_CAPTURE')
    out['pg-ops.h']=literal(names['c_task_host.rs'],'PG_HOST')
    out['pg-bridge.h']=dispatcher(names['c_task_http.rs'])
    out['contains.h']=literal(names['c_task.rs'],'STRING_CONTAINS_STEP')
    sequence=['pg-platform.h','pg-client.h','resources.h','pg-http.h','pg-db.h',
              'kernel.h','pg-transport.h','pg-capture.h']
    out['pg-base.h']=''.join('#include <'+name+'>\n' for name in sequence)
    for name,text in out.items():
        check(name==Path(name).name and 0<len(text.encode())<=1000000,name)
        check(not re.search(r'\b(?:KuTaskFrame_\d+|KuTaskInstance_\d+|ku_task_\d+_\w+|'
                            r'ku_main|__ku_closure_\d+)\b|/Users/',text),('application-bound runtime',name))
    return out

def package(args):
    output=args.out.absolute()
    files=assemble(args.header.resolve(strict=True),args.runtime.resolve(strict=True),
                   args.backend.resolve(strict=True),args.space.resolve(strict=True))
    approved={name:sha(data.encode()) for name,data in sorted(files.items())}
    check(not output.exists() and not output.is_symlink(),'use a fresh private output')
    output.mkdir(mode=0o700)
    for name,text in sorted(files.items()):
        with (output/name).open('xb') as f:f.write(text.encode())
    check({p.name:sha(p.read_bytes()) for p in output.iterdir()}==approved,'copy drift')
    inputs={f:sha((HERE/f).read_bytes()) for f in ('pack.py','pg-cell.h','pg-register.h','pg_host.ku')}
    manifest=dict(profile='stage5-http-pg',abi=1,sources=LOCK,space=WHITESPACE,
                  task=MANIFEST,service=HTTP,files=approved,inputs=inputs)
    with (output/'pg-runtime.json').open('x') as f:json.dump(manifest,f,sort_keys=True,indent=2)
    print('runtime',output,sha((output/'pg-runtime.json').read_bytes()),flush=True)

if __name__=='__main__':
    p=argparse.ArgumentParser()
    for name in ('header','runtime','backend','space','out'):p.add_argument('--'+name,type=Path,required=True)
    package(p.parse_args())
