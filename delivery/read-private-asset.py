"""Download a marker-checked asset by verified HTTPS ranges; credentials never follow the redirect."""
import concurrent.futures
import hashlib
import http.client
import json
from pathlib import Path
import re
import subprocess
import sys
from urllib.parse import urlsplit


def download(meta, dest):
    api = urlsplit(meta['apiUrl'])
    assert api.scheme == 'https' and api.hostname == 'api.github.com'
    assert re.fullmatch('/repos/fengyanweb/ku/releases/assets/[0-9]+', api.path)
    key = subprocess.check_output(['gh','auth','token'],text=True).strip()
    gh = http.client.HTTPSConnection(api.hostname,timeout=25)
    try:
        gh.request('GET',api.path,headers={'Authorization':'Bearer '+key,'Accept':'application/octet-stream','User-Agent':'Ku-package-verification'})
        r = gh.getresponse()
        assert r.status == 302, ('asset metadata HTTP',r.status)
        cdn = urlsplit(r.getheader('Location'))
    finally:
        gh.close()
        del key
    assert cdn.scheme=='https' and cdn.hostname and cdn.hostname.endswith('.githubusercontent.com')
    total = meta['size']
    assert 0 < total < 1024**3 and re.fullmatch('sha256:[0-9a-f]{64}',meta['digest'])
    with dest.open('xb') as f:
        f.truncate(total)
    def receive(start):
        end=min(total,start+4*1024**2)-1
        conn=http.client.HTTPSConnection(cdn.hostname,timeout=60)
        try:
            conn.request('GET',cdn.path+'?'+cdn.query,headers={'User-Agent':'Ku-package-verification','Range':f'bytes={start}-{end}'})
            r=conn.getresponse()
            assert r.status==206 and r.getheader('Content-Range')==f'bytes {start}-{end}/{total}', (r.status,r.getheader('Content-Range'))
            data=r.read(end-start+2)
            assert len(data)==end-start+1
            with dest.open('r+b') as output:
                output.seek(start)
                output.write(data)
        finally:
            conn.close()
    with concurrent.futures.ThreadPoolExecutor(max_workers=6) as workers:
        for _ in workers.map(receive,range(0,total,4*1024**2)):pass
    h=hashlib.sha256()
    with dest.open('rb') as f:
        for b in iter(lambda:f.read(1048576),b''):h.update(b)
    assert 'sha256:'+h.hexdigest()==meta['digest']


if __name__ == '__main__':
    download(json.loads(Path(sys.argv[1]).read_bytes()), Path(sys.argv[2]))
