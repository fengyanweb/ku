#!/usr/bin/env python3
"""Exercise *prebuilt* subtool-http binaries sequentially. No compilation.
One temporary loopback connection per case. Never launches a shell or database.
Only the first connection can wait for bind; no request is retried.
"""
import argparse
from hashlib import sha256
import http.client
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time

HOST='127.0.0.1'
ENTRY='apps/subtool/src/server.ku'
FROZEN='659687c8214b6eb01353a039e06bb759a16120df3c09ca92cc5593effeba5bf5'
SRT='1\n00:00:01,000 --> 00:00:02,250\n你好 Ω\nsecond line\n\n'
VTT='WEBVTT\n\n00:00:01.000 --> 00:00:02.250\n你好 Ω\nsecond line\n\n'
SHIFTED='1\n00:00:00,000 --> 00:00:00,750\n你好 Ω\nsecond line\n\n'
PLUS='1\n00:00:01,125 --> 00:00:02,375\n你好 Ω\nsecond line\n\n'
LIMIT=262144
CASES=[
    ('GET','/health','',200,'ok'),
    ('POST','/convert?to=vtt',SRT,200,VTT),
    ('POST','/convert',SRT,400,'expected --to srt or --to vtt'),
    ('POST','/shift?time=-1500',SRT,200,SHIFTED),
    ('POST','/shift?time=no',SRT,400,'expected signed integer milliseconds'),
    ('POST','/shift?time=125',SRT,200,PLUS),
    ('POST','/convert?to=srt',VTT,200,SRT),
    ('POST','/shift',SRT,400,'expected signed integer milliseconds'),
    ('POST','/convert?to=vtt','',400,'line 1: missing subtitle data'),
    ('POST','/convert?to=vtt',None,413,None),
    ('POST','/convert?to=vtt',SRT,200,VTT),
    ('GET','/health','',200,'ok'),
]


def require(check, detail):
    if not check: raise AssertionError(detail)


def digest(path):
    h=sha256()
    with path.open('rb') as data:
        for block in iter(lambda:data.read(131072), b''): h.update(block)
    return h.hexdigest()


def port_number(port=0):
    with socket.socket(socket.AF_INET,socket.SOCK_STREAM) as s:
        if port: s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
        s.bind((HOST,port))
        return s.getsockname()[1]


def connect(port,proc,first):
    end=time.monotonic()+6
    while True:
        require(proc.poll() is None, ('listener exited early',proc.returncode))
        request=http.client.HTTPConnection(HOST,port,timeout=12)
        try:
            request.connect()
            require(proc.poll() is None and request.sock.getpeername()==(HOST,port),'wrong listener')
            return request
        except ConnectionRefusedError:
            request.close()
            if not first or time.monotonic()>=end: raise
            time.sleep(0.025)
        except BaseException:
            request.close()
            raise


def exchange(port,proc,i,case):
    method,target,request,expected_status,expected_body=case
    link=connect(port,proc,i==0)
    try:
        headers={'Connection':'close','Content-Type':'text/plain; charset=utf-8'}
        if request is None:
            # Header-only rejection. The service must reject before reading a body.
            headers['Content-Length']=str(LIMIT+1)
            link.request(method,target,headers=headers)
        else:
            link.request(method,target,request.encode(),headers)
        response=link.getresponse()
        body=response.read(LIMIT+1)
        require(len(body)<=LIMIT,(target,'response too large'))
        mime=response.getheader('Content-Type','')
        length=response.getheader('Content-Length')
        require(length is None or int(length)==len(body),('content length',length,len(body)))
        require(response.status==expected_status,(target,expected_status,response.status,body[:240]))
        if expected_body is not None:
            require(body==expected_body.encode(),(target,expected_body,body[:240]))
            require(mime.lower()=='text/plain; charset=utf-8',(target,mime))
        return dict(method=method,path=target,status=response.status,content_type=mime,size=len(body),
                    body_sha256=sha256(body).hexdigest(),request_sha256=sha256((request or '').encode()).hexdigest(),
                    declared_bytes=LIMIT+1 if request is None else len(request.encode()))
    finally:
        link.close()


def run(root,label,binary):
    work=root/label
    work.mkdir()
    env=dict(HOME=str(work),TMPDIR=str(work),LC_ALL='C',PATH='/usr/bin:/bin',
             KU_EVENT_LOOPS='1',KU_HTTP_MAX_REQUESTS=str(len(CASES)))
    fingerprint=digest(binary)
    port=port_number()
    rows=[]
    with tempfile.TemporaryFile(dir=work) as stdout,tempfile.TemporaryFile(dir=work) as stderr:
        proc=subprocess.Popen([binary,'--port',str(port)],cwd=work,env=env,
                              stdin=subprocess.DEVNULL,stdout=stdout,stderr=stderr)
        try:
            for i,case in enumerate(CASES):
                rows.append(exchange(port,proc,i,case))
            require(proc.wait(timeout=12)==0,('service did not exit cleanly',proc.returncode))
        except BaseException:
            print(label,'completed',len(rows),'cases; failing case',CASES[len(rows)][:2] if len(rows)<len(CASES) else 'exit',flush=True)
            raise
        finally:
            if proc.poll() is None:
                proc.terminate()
                try: proc.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=3)
            stderr.seek(0)
            errors=stderr.read(2048)
            if errors: print(label,'service stderr',errors,flush=True)
        require(not errors,'unexpected service diagnostic')
    require(port_number(port)==port,'port not released')
    require(digest(binary)==fingerprint and not list(work.iterdir()),'changed binary or leftover files')
    return dict(label=label,exe=str(binary),sha256=fingerprint,pid=proc.pid,port=port,
                exit=proc.returncode,port_rebound=True,completed=len(rows),rows=rows)


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--reference',type=Path,required=True,help='real Stage0 native binary of apps/subtool/src/server.ku')
    p.add_argument('--candidate',type=Path,required=True,help='actual self-hosted binary of the same entry')
    p.add_argument('--fixtures',type=Path,required=True,help='repository root')
    p.add_argument('--receipt',type=Path)
    args=p.parse_args()
    programs=[x.resolve(strict=True) for x in (args.reference,args.candidate)]
    require(not programs[0].samefile(programs[1]),'expected two independently built files')
    require(all(x.is_file() and os.access(x,os.X_OK) for x in programs),'expected executable files')
    app=args.fixtures/ENTRY
    require(digest(app)==FROZEN,'the original case 179 entry changed')
    if args.receipt: require(not os.path.lexists(args.receipt),'receipt exists')
    data={'entry':ENTRY,'entry_sha256':FROZEN,'runs':[],'equal':False}
    try:
        with tempfile.TemporaryDirectory(prefix='ku-case179-') as td:
            for label,path in zip(('reference','candidate'),programs):
                report=run(Path(td).resolve(),label,path)
                data['runs'].append(report)
                print(label,report['completed'],'correct, rc=0, port released', report['sha256'],flush=True)
            require(data['runs'][0]['rows']==data['runs'][1]['rows'],'candidate/reference output mismatch')
            require(digest(app)==FROZEN,'application changed during verification')
            data['equal']=True
    finally:
        if args.receipt:
            with args.receipt.open('x') as file: json.dump(data,file,indent=2)
    print('matched all',len(CASES),'status codes, bodies and MIME types')


if __name__=='__main__':
    main()
