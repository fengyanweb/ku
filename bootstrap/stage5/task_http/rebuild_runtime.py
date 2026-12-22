"""Build-time only. Read locked native-runtime sources, never a generated application."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re

HERE=Path(__file__).resolve().parent
LOCK='1e80bea0fe7652ae67e1380c20dee721efb7c606d861bb6b41fb17b0f5f93de4'
QUOTED=r'"(?:[^"\\]|\\.)*"'
MARKER=r'@[A-Z][A-Z_0-9]*@'


def require(test,msg):
    if not test:
        raise ValueError(msg)


def digest(data):
    return sha256(data).hexdigest()


def substitute(template,macros):
    holes=set(re.findall(MARKER,template))
    require(holes==set(macros),('unexpected template holes',holes,set(macros)))
    # Single pass. Replacements cannot introduce new executable directives.
    text=re.sub(MARKER,lambda m:macros[m[0]],template)
    require(not re.search(MARKER,text),'unresolved placeholder')
    return text


class Runtime:
    def __init__(self,repo):
        self.repo=repo.resolve(strict=True)
        raw=(HERE/'runtime.sha256').read_bytes()
        require(digest(raw)==LOCK,'runtime lock identity changed')
        self.paths={}
        self.inputs={}
        self.blobs={}
        for row in raw.decode('ascii').splitlines():
            expected,path=row.split('  ')
            key=Path(path).name
            require(key not in self.paths and re.fullmatch('[a-f0-9]{64}',expected),'bad runtime lock')
            self.paths[key]=path,expected

    def source(self,key):
        if key not in self.blobs:
            name,expected=self.paths[key]
            path=self.repo/name
            require(path.is_file() and not path.is_symlink() and path.resolve()==path,
                    ('not regular runtime source',name))
            raw=path.read_bytes()
            require(digest(raw)==expected,('unapproved runtime source',name))
            self.inputs[name]=expected
            self.blobs[key]=raw.decode('utf8')
        return self.blobs[key]

    def raw(self,component,constant):
        src=self.source('c_task'+('_'+component if component else '')+'.rs')
        marker='const '+constant+': &str = r#"'
        require(src.count(marker)==1,('unknown raw C definition',constant))
        text,stop,_=src.partition(marker)[2].partition('"#;')
        require(stop and text and '"#' not in text,('invalid raw C',constant))
        return text

    def limits(self):
        # Pair each actual macro template with its argument in emit_runtime.
        # Do not assume that similarly named public/private budgets agree.
        emit=self.source('c_task_driver.rs').partition('const DRIVER_ABI:')[0]
        names=re.findall(r'#define (KU_TASK_DRIVER_\w+) \(\(size_t\)\{\}u\)',emit)
        keys=re.findall(r'super::task_range::(COMPUTE_\w+),',emit)
        definitions=self.source('c_task_range.rs')
        values=dict(re.findall(r'^pub\(super\) const (COMPUTE_\w+): usize = (\d+);$',definitions,re.M))
        require(len(names)==len(set(names))==len(keys)==9,'driver compute definitions changed')
        return ''.join('#define '+name+' ((size_t)'+values[key]+'u)\n' for name,key in zip(names,keys))

    def kernel(self):
        text=(self.raw('','FRAME_ABI')+self.raw('control','CONTROL_ABI')+self.limits()+
              self.raw('driver','DRIVER_ABI')+self.raw('blocking','TOKEN'))
        for layer,version in (('FRAME',5),('CONTROL',2),('DRIVER',12)):
            require(text.count('#define KU_TASK_%s_ABI_VERSION %du\n'%(layer,version))==1,
                    ('task ABI version',layer))
        return text

    def client(self):
        body=self.source('c_http_client.rs').split('pub(super) fn emit(',1)[1].split(
            'pub(super) fn intrinsic_expr(',1)[0]
        flags=[json.loads(x) for x in re.findall(r'out\.push_str\(('+QUOTED+r')\);',body)]
        require(len(flags)==4 and flags[0]=='#define KU_TASK_OUTBOUND_HTTP 1\n'
                and flags[1]=='#define KU_HTTP_CLIENT_SYNC 1\n','native HTTP feature declarations')
        return flags[0]+flags[2]+self.source('ku_native_http_client.h')+self.source(
            'c_http_client_runtime.c')+flags[3]

    def transport(self):
        flags=''.join('#define KU_TASK_BLOCKING_%s %d\n'%(name,int(name=='NETWORK'))
                      for name in ('FILES','NETWORK','DIRECTORY','PG'))
        return (flags+self.raw('blocking','RUNTIME')+self.raw('blocking','NETWORK_RUNTIME')+
                self.source('c_task_reactor.h')+self.source('c_task_reactor.c')+
                '#if defined(KU_TASK_OUTBOUND_HTTP)\n'+self.source('c_task_http_client.c')+'#endif\n')

    def dispatch(self):
        # Keep both sides of the real driver-ticket and lease checks intact.
        src=self.source('c_task_adapter.rs').split('fn emit_value_dispatch(',1)[1].split(
            'fn supported_type(',1)[0]
        constants=[json.loads(x) for x in re.findall(QUOTED,src)]
        prefix,token,case,suffix=constants
        require(token=='@MAX_KINDS@' and token in prefix and 'switch(value->function_id)' in prefix
                and 'operations.take_payload' in case and 'ku_task_driver_unlock' in suffix,
                'task callback ABI changed')
        return prefix+'@DISPATCH_CASES@'+suffix

    def root(self,network):
        src=self.source('c_task_root.rs').split('const ROOT_PREFIX:',1)[0]
        branch=r'('+QUOTED+r'|[A-Z_]+)'
        conditional=(r'\.replace\(\s*"('+MARKER+r')",\s*if (network|blocking)\s*\{\s*'+
                     branch+r'\s*\}\s*else\s*\{\s*'+branch+r'\s*\}\s*,?\s*\)')
        values={}
        for token,condition,yes,no in re.findall(conditional,src):
            item=yes if network else no
            values[token]=json.loads(item) if item.startswith('"') else self.raw('root',item)
        require(len(values)==10,('root branch contract',sorted(values)))
        values.update({'@ENTRY@':'@@entry@@','@INSTANCES@':'@@instances@@'})
        template=self.raw('root','ROOT_PREFIX')+'@INSTANCES@'+self.raw('root','ROOT_BODY')
        return substitute(template,values).replace('@@entry@@','@ENTRY@').replace('@@instances@@','@INSTANCES@')

    def extract(self,profile):
        require(profile in ('kernel','timer','json','http'),'unknown task features')
        network=profile=='http'
        objects=profile in ('json','http')
        files={}
        if network:
            files['client.h']=self.client()
        files['resources.h']=self.source('c_runtime_config.c')
        files['kernel.h']=self.kernel()
        if profile=='kernel':
            return files
        if network:
            files['transport.h']=self.transport()
        header='#define KU_TASK_HTTP_TYPES 1\n' if network else ''
        header+='@OUTCOME_DECLARATIONS@'+self.raw('host','HOST_ABI')
        if network:
            header+=self.source('c_task_http_headers.c')+self.raw('host','BLOCKING_HOST')+self.raw('host','NET_HOST')
        if objects:
            header+=self.raw('host','JSON_HOST')+self.source('c_task_json.c')
        files['host.h.in']=header+'@TASK_PROTOTYPES@'
        files['adapter.h']=self.raw('adapter','ADAPTER_ABI')
        if network:
            files['adapter.h']+=self.raw('adapter','HTTP_ADAPTER_ABI')+self.source('c_task_http_ranges.c')
        files['dispatch.h.in']=self.dispatch()
        files['root.h.in']=self.root(network)
        # Reject captured program statements, typed instances, record
        # declarations and any unexpected absolute compiler-host path.
        for name,text in files.items():
            require(not re.search(r'\b(?:KuTaskFrame_\d+|KuTaskInstance_\d+|ku_task_\d+_\w+|'
                                  r'ku_task_frame_\d+_\w+|KuStruct___ku_task_record_\w+|'
                                  r'__ku_closure_\d+|ku_main)\b|/Users/',text),('bound application',name))
        return files



def fragments(rt,network):
    # These are the only template families applicable to immediate-await,
    # owned parameters, terminal catches and no finally. The incoming HTTP
    # server request helpers and scoped/finally variants remain excluded.
    selected=['ADAPTER_FUNCTION','START_BODY','VALUE_START','EXIT_DEADLINE',
              'RECONCILE_HELPER','RECONCILE_AFTER_RESUME',
              'CANCEL_RECEIPTS','READ_RECEIPTS','WAIT_RECEIPTS']
    if network: selected.append('BLOCKING_CLEANUP')
    result={}
    for name in selected:
        text=rt.raw('adapter',name)
        require(not re.search(r'\b(?:KuTaskFrame_\d+|KuTaskInstance_\d+|ku_task_\d+_\w+|'
                              r'KuStruct___ku_task_record_\w+|__ku_closure_\d+|ku_main)\b',text),
                ('factory has bound application data',name))
        result[name.lower()+'.c.in']=text
    return result




PRELUDE='ed4d17ff41228ac6a4e635c4f5af3e9c144547738a91802e62262d6efd576a30'
NET_SOURCE='b1ec5c3c789583e25731bb9023c9c10a5649301e8b26f887feecf2a21a28cc6a'
BYTES='063ef0a5f0d11fb8751c6c824082bbeb89393de489fd100b56b8e6ac406c0aed'
OUTPUT='ffc75ed220744eb40b827d0e2ffae13d356b54c9d156751dcfc3e4afc6828fb3'
def locked(path,sha):
    require(path.is_file() and not path.is_symlink(),('missing library',path))
    raw=path.read_bytes()
    require(digest(raw)==sha,('unexpected library',path))
    return raw.decode()


def base_abi(rt,network):
    # The previously sealed public standard-library header contains no user
    # application. Drop service registration, callback types and server loop.
    text=standard_header(rt.repo)
    boundary=rt.source('c_runtime_config.c')
    require(text.count(boundary)==1,'unexpected standard runtime boundary')
    text=text.split(boundary,1)[0]
    # Pure Task printing uses the small ordinary writer. Do not retain the
    # service queue, its worker or a synchronous response failure signal.
    output=locked(rt.repo/'src/backend/c_service_output.rs',OUTPUT)
    pieces=re.findall(r'r#"(.*?)"#,',output,re.S)
    require(len(pieces)==1 and 'static int ku_output_flush(' in pieces[0],'ordinary output ABI')
    start=text.index('#define KU_SERVICE_OUTPUT_SUPPORTED 1\n')
    stop=text.index('#define KU_MAX_CALL_DEPTH ',start)
    text=text[:start]+pieces[0]+'\n'+text[stop:]
    require(text.count('#define KU_HTTP_RESPONSE_SYNC 1\n')==1,'response policy')
    text=text.replace('#define KU_HTTP_RESPONSE_SYNC 1\n','')
    text=''.join(line for line in text.splitlines(keepends=True)
                 if 'KuClosure_fn_' not in line and 'ku_closure_drop_fn_' not in line)
    require(not re.search(r'\b(?:ku_main|main|ku_task_\w+|__ku_closure_\w+)\s*\(|/Users/|KU_FEATURE_SERVICE_OUTPUT',text),
            'application declaration in standard header')
    text+='\n'+result('bool','bool','')
    for key,c in (('int','int64_t'),('str','KuString'),('bool','bool')):
        if key!='int':
            text+=f'typedef struct {{ size_t len; {c}* data; size_t capacity; }} KuArray_{key};\n'
            clear='for (size_t i=a->len;i;i--) ku_string_drop(&a->data[i-1]);' if key=='str' else ''
            text+=f'static void ku_array_drop_{key}(KuArray_{key}* a) {{ if (!a) return; {clear} free(a->data); *a=(KuArray_{key}){{0}}; }}\n'
        text+=result('array_'+key,'KuArray_'+key,f'ku_array_drop_{key}(&p->value);')
    if network:
        source=locked(rt.repo/'src/backend/c.rs',NET_SOURCE)
        def block(name,next_name):
            body=source.split('fn '+name+'(',1)[1].split('fn '+next_name+'(',1)[0]
            pieces=re.findall(r'r#"(.*?)"#,',body,re.S)
            require(len(pieces)==1,('runtime C template changed',name))
            return pieces[0]
        text+='''typedef struct KuBytes { uint8_t* ptr; size_t len; size_t capacity; uint8_t storage; } KuBytes;
enum { KU_BYTES_STATIC=0, KU_BYTES_OWNED=1 };
static KuBytes ku_move_bytes(KuBytes*);
static KuBytes ku_clone_bytes(KuBytes);
static void ku_drop_bytes(KuBytes*);
typedef struct KuNetClient KuNetClient;
static KuNetClient* ku_move_net_client(KuNetClient**);
static KuNetClient* ku_clone_net_client(KuNetClient*);
static void ku_drop_net_client(KuNetClient**);
'''
        text+=result('net_client','KuNetClient*','ku_drop_net_client(&p->value);')
        text+=result('bytes','KuBytes','ku_drop_bytes(&p->value);')
        text+=block('emit_windows_socket_runtime','program_uses_bytes')
        text+=locked(rt.repo/'src/backend/c_bytes_storage.c',BYTES)
        text+=block('emit_net_runtime','program_uses_redis')
    return text


def result(suffix,c,drop):
    t='KuResult_'+suffix
    return f'''typedef struct {t} {{ bool ok; {c} value; KuError error; }} {t};
static {t} ku_result_move_{suffix}({t}* p) {{ {t} value=*p; *p=({t}){{0}}; return value; }}
static void ku_result_drop_{suffix}({t}* p) {{
  if (!p) return;
  if (p->ok) {{ {drop} }} else ku_error_drop(&p->error);
  *p=({t}){{0}};
}}
'''




LIFECYCLE='f0c2cd9f7e5a763709e77c9c3ecf894ed5cbb5039a1951f8ec437e26e16e40c6'


def seal(repo,output):
    rt=Runtime(repo)
    files={'base.h':base_abi(rt,False),'network.h':base_abi(rt,True),
           'lifecycle.c.in':locked(HERE/'lifecycle.c.in',LIFECYCLE)}
    files.update(fragments(rt,True))
    for profile in ('timer','json','http'):
        for key,data in rt.extract(profile).items():
            name=profile+'-'+key if key in ('host.h.in','adapter.h','root.h.in') else key
            require(files.setdefault(name,data)==data,('profile collision',name))
    for name,text in files.items():
        require(re.fullmatch('[a-z._-]+',name) and 0<len(text.encode())<=2**21,('invalid template',name))
        require(not re.search(r'\b(?:KuTaskFrame_\d+|KuTaskInstance_\d+|ku_task_\d+_\w+|'
                              r'KuStruct___ku_task_record_\w+|__ku_closure_\d+|ku_main)\b|/Users/',text),
                ('bound application',name))
    hashes={name:digest(data.encode()) for name,data in sorted(files.items())}
    manifest={'schema':1,'inputs':rt.inputs,'lock':LOCK,'files':hashes,
              'abi':[PRELUDE,OUTPUT,NET_SOURCE,BYTES,LIFECYCLE]}
    output.mkdir()
    for name,value in files.items():
        (output/name).write_bytes(value.encode())
    (output/'manifest.json').write_text(json.dumps(manifest,indent=2,sort_keys=True)+'\n')
    return hashes




# Reuse the exact Stage5 standard header. The synchronous registration
# bridge was appended after the common prelude. Strip only that addition,
# verify the full pre-bridge header, then select the shared prefix.
import sys
import tempfile
sys.dont_write_bytecode=True


def standard_header(repo):
    import copy_http
    with tempfile.TemporaryDirectory() as directory:
        root=Path(directory)
        copy_http.copy_http(repo/'src/backend',root)
        data=(root/'ku_stage_http.h').read_bytes()
    old=copy_http.REGISTER+copy_http.BRIDGE
    require(data.count(old)==1,'standard registration ABI changed')
    raw=data.replace(old,copy_http.REGISTER,1)
    require(digest(raw)==PRELUDE,'standard header prelude drift')
    return raw.decode()


def main():
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--repo',type=Path,required=True,help='Ku library sources matching runtime.sha256')
    cli.add_argument('--stage5',type=Path,default=HERE.parent,help='directory with copy_http.py and sync-http.in')
    cli.add_argument('--out',type=Path,required=True,help='new static template directory')
    args=cli.parse_args()
    sys.path.insert(0,str(args.stage5.resolve(strict=True)))
    output=args.out.absolute()
    if output.exists() or output.is_symlink():
        raise ValueError('refusing to replace template directory')
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        target=Path(tmp)/'templates'
        files=seal(args.repo,target)
        identity=digest((target/'manifest.json').read_bytes())
        require(identity=='7fda906d078e9aaab3cb1582201660fff852bbed17da9292b218ad3d2de60b11',
                'rebuilt runtime differs from reviewed template set')
        require(not output.exists() and not output.is_symlink(),'output now exists')
        target.rename(output)
    print('runtime fragments',len(files),'SHA256',identity)


if __name__=='__main__':
    main()
