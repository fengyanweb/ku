"""Fold only implementation fragments with a single consumer."""
from pathlib import Path
import hashlib
import re

# The surviving file already imports every public name that it calls in
# its implementation companion. Outside modules retain their original imports.
FOLDS=[
    ('pg_async_factory','pg_async_storage','pg_async_drive'),
    ('pg_get','get_step','get_frame'),
    ('pg_rows','pg_row_storage'),
    ('pg_wait','pg_wait_core'),
    ('pg_end','end_emit'),
    ('outer_frame','outer_host'),
    ('child_factory','child_driver'),
    ('pg_block','pg_layout'),
]
IMPORT=re.compile(r'^import\s*\{([^}]+)\}\s*from\s*"([^"]+)"\s*$')
DECL=re.compile(r'^(?:fn|struct) ([A-Za-z_]\w*)\b',re.M)
LEX=re.compile(r'//[^\n]*|"(?:[^"\\]|\\.)*"|[A-Za-z_0-9]+|\S')

def need(cond,why):
    if not cond: raise ValueError(why)
def sha(raw):
    return hashlib.sha256(raw).hexdigest()
def read(p,pin=None):
    need(p.resolve(strict=True)==p and p.is_file(),p)
    raw=p.read_bytes()
    need(not pin or sha(raw)==pin,('changed file',p))
    return raw
def checkparts(raw):
    src=raw.decode()
    body=[]
    imports={}
    names={}
    defs=DECL.findall(src)
    need(len(defs)==len(set(defs)),('duplicate definitions',defs))
    for line in src.splitlines(keepends=True):
        if not line.startswith('import '):
            body.append(line)
            continue
        m=IMPORT.fullmatch(line)
        need(m,('unexpected import',line))
        dest=m[2]
        for name in map(str.strip,m[1].split(',')):
            need(re.fullmatch(r'[A-Za-z_]\w*',name) and name not in defs and name not in names,
                 ('ambiguous binding',line,name))
            names[name]=dest
            imports.setdefault(dest,[]).append(name)
    return imports,set(defs),''.join(body)

def fold(units,stems):
    keys=['src/'+s+'.ku' for s in stems]
    name=keys[0]
    group={k:checkparts(units[k]) for k in keys}
    private={'./'+Path(k).name:k for k in keys[1:]}
    for key,raw in units.items():
        if key in group or not key.endswith('.ku'): continue
        for ref in private:
            need(('"'+ref+'"') not in raw.decode(),('external implementation reference',key,ref))
    defs=set()
    targets={}
    inputs={}
    for key,(imports,local,body) in group.items():
        need(not defs&local,('colliding declarations',key,local&defs))
        defs.update(local)
        for ref,items in imports.items():
            if ref in private:
                need(ref in group[name][0],('missing internal import',name,ref))
                continue
            for symbol in items:
                need(targets.setdefault(symbol,ref)==ref,('conflicting import',name,symbol))
                inputs.setdefault(ref,{})[symbol]=True
    need(not defs.intersection(targets),('import shadows declaration',name))
    for ref,key in private.items():
        required=group[name][0][ref]
        for symbol in required:
            need(symbol in group[key][1] and symbol[0].isupper(),('private or missing',symbol))
    for key,(imports,local,body) in group.items():
        # Reject an accidental unbound call becoming visible after the fold.
        original=local.union(*(set(items) for items in imports.values()))
        tokens=' '.join(t for t in LEX.findall(body) if not t.startswith(('//','"')))
        for extra in defs.union(targets)-original:
            need(not re.search(r'(?<![.\w])\b'+re.escape(extra)+r'\s*\(',tokens),('new binding',key,extra))
    headers=''.join('import { '+', '.join(bindings)+' } from "'+ref+'"\n' for ref,bindings in inputs.items())
    merged=headers+'\n'+'\n'.join(part[2] for part in group.values())
    counted=len(LEX.findall(merged))
    need(counted<4096 and len(merged.encode())<32768,('oversized fold',name,counted))
    need(set(DECL.findall(merged))==defs,('definition drift',name))
    proof=dict(sources={k:sha(units[k]) for k in keys},tokens_upper_bound=counted,merged=sha(merged.encode()))
    for k in keys[1:]: del units[k]
    units[name]=merged.encode()
    return proof
