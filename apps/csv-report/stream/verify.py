"""Independent, bounded input oracle and command-line tests for csv-stream."""
import argparse
from collections import Counter
import csv
import hashlib
import io
import json
import math
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time


def checked(cmd, work, *, timeout=40, fail=None):
    p = subprocess.run(cmd, cwd=work, capture_output=True, stdin=subprocess.DEVNULL, timeout=timeout)
    if fail is not None:
        if p.stdout or p.returncode != 1 or fail not in p.stderr.decode():
            raise AssertionError((cmd, p.returncode, p.stdout[:100], p.stderr[:500]))
    elif p.returncode or p.stderr:
        raise AssertionError((cmd, p.returncode, p.stderr[:500]))
    return p.stdout


def edges(exe, root, classic):
    source = root / '源 数据.csv'

    def run(*args, **kw):
        return checked([exe, source.name, *args], root, **kw)

    # Escaped field plus {"d":"..."} occupies exactly the FFI byte limit.
    # The second and third commas must not overflow a single replay chunk.
    full = '\x01' * 166665 + 'aa'
    source.write_text('n,d\n1,x\n2,' + full + '\n3,' + full + '\n4,y\n', encoding='utf-8')
    args = ['--select', 'd', '--format', 'json']
    unsorted = run(*args)
    assert json.loads(unsorted) == [{'d': s} for s in ('x', full, full, 'y')]
    assert run(*args, '--sort', 'n') == unsorted
    print('PASS exact bridge bound, repeated full JSON rows with commas',flush=True)

    small = [['甲', '1'], ['乙', '  '], ['甲', '-2'], ['甲', '3.25'], ['""\r\n,', '.003'],
             ['相消', '1e14'], ['相消', '.001'], ['相消', '-1e14'], ['\ufeff', '1e-99']]
    data = io.StringIO(newline='')
    csv.writer(data).writerows([['组', '值'], *small])
    source.write_bytes(data.getvalue().encode('utf-8-sig'))
    if classic:
        for fmt in ('csv', 'json'):
            for args in [[], ['--select', '组'], ['--where', '组', '甲', '--min', '值', '0'],
                         ['--value', '值'], ['--value', '值', '--group', '组', '--sort', 'p95'],
                         ['--value', '值', '--group', '组', '--sort', 'missing', '--desc'],
                         ['--group', '组', '--value', '值', '--where', '组', 'missing'],
                         ['--sort', '值', '--desc']]:
                args = [*args, '--format', fmt]
                other = checked([classic, source.name, *args], root)
                actual = run(*args)
                assert actual == other, (args, actual[:500], other[:500])
    export = root / '新 文件.json'
    assert not run('--value', '值', '--format', 'json', '-o', export.name)
    previous = export.read_bytes()
    assert json.loads(previous)[0]['count'] == len(small)-1
    run('-o', export.name, fail='')
    assert export.read_bytes() == previous

    # A short exponent can expand into more than 128 bytes of wire text.
    # Repeat to cover full replay chunks ending at different offsets.
    values = ['1e-300', '-5e-324', '1e200', '1e-126']
    source.write_text('g,v\n'+''.join(f'{g},{x}\n' for g,x in enumerate(values))*121)
    args = ['--value', 'v', '--group', 'g', '--format', 'json']
    report = run(*args)
    if classic:
        assert report == checked([classic, source.name, *args], root)
    rows = json.loads(report)
    assert len(rows) == len(values)
    for i,x in enumerate(values):
        assert rows[i]['count'] == 121
        assert rows[i]['median'] == rows[i]['p95'] == float(x)

    # Each special sequence spans read boundaries. Compare the entire value.
    for special in [b'""', '😀'.encode(), b'\r\n']:
        for split in [None, 65535, 131071]:
            header = b'k,v\r\n'
            start = split if split else 65535-len(header)
            long = b'"' + b'a' * (start-1) + special + b'long\nend",1\r\n'
            source.write_bytes(header+long+b'last,3')
            rows = json.loads(run('--format','json'))
            with source.open(newline='', encoding='utf-8') as f:
                assert rows == list(csv.DictReader(f))
    for eol in [b'\r', b'\r\n']:
        source.write_bytes(b'"'+b'a'*65529+b'""x",v'+eol+b'first,2'+eol)
        assert json.loads(run('--value', 'v','--format','json'))[0]['sum'] == 2
    for raw, note in [(b'', 'header'), (b'name,v\n"open,1', 'unterminated'),
                      (b'name,v\na,1\nb,2,c\n','record 3'),
                      (b'name,v\na,1\nb,NaN\n', 'record 3'),
                      (b'name,v\n'+b'a'*262145+b',1\n', '256 KiB'),
                      (b'name,v\n\xff,1\n', 'UTF-8'),
                      (b'name,v\n\x00,3\n','UTF-8'),
                      (b'name,v\n'+b'q,1\n'*25000+b'"partial,1\n','unterminated')]:
        source.write_bytes(raw)
        run('--value','v','-o','bad',fail=note)
        assert not (root/'bad').exists()
    # A valid input record can still overflow its JSON row after escaping.
    source.write_bytes(b'name,v\n'+b'\x01'*170000+b',1\n')
    run('--format', 'json', '-o', 'bad', fail='json.stringify output is too large')
    assert not (root / 'bad').exists()
    # Two valid cells can exceed the record limit only when combined.
    source.write_bytes(b'name,v\n'+b'\x01'*85000+b','+b'\x01'*85000+b'\n')
    run('--format', 'json', '-o', 'bad', fail='JSON row exceeds')
    assert not (root / 'bad').exists()
    source.write_bytes(b'name,v\n'+b''.join(b'g%d,1\n'%i for i in range(4097)))
    run('--value','v','--group','name',fail='4096')
    assert json.loads(run('--value','v','--where','name','none','--format','json'))[0]['mean'] is None
    assert json.loads(run('--value','v','--group','name','--where','name','none','--format','json')) == []
    assert not list(root.glob('*.ku-??????'))
    print('PASS UTF-8, BOM, quoted CRLF, long records, bad-input cleanup, no replacement, empty summaries',flush=True)


def stable(exe, root):
    source, dest = root/'排序.csv', root/'排序结果.json'
    n=170000
    with source.open('w', newline='') as out:
        writer=csv.writer(out)
        writer.writerow(['row','key'])
        for i in range(n):
            writer.writerow([i, '' if i%7==6 else i%7])
    checked([exe, source, '--select','row','--sort','key','--desc','--format','json','-o',dest],root)
    expected=hashlib.sha256(b'[')
    first=True
    for k in (5,4,3,2,1,0,6):
        for i in range(k,n,7):
            if not first: expected.update(b',')
            expected.update(b'{"row":"%d"}'%i)
            first=False
    expected.update(b']\n')
    actual=hashlib.sha256()
    with dest.open('rb') as inp:
        for s in iter(lambda:inp.read(65536),b''):actual.update(s)
    assert expected.digest()==actual.digest()
    assert dest.stat().st_size>1000000
    print('PASS stable external sort, duplicates, nulls last, JSON',n,dest.stat().st_size,actual.hexdigest(),flush=True)
    source.unlink()
    dest.unlink()


def generate(source, n, groups):
    counts=[Counter() for _ in range(groups)]
    blanks=[0]*groups
    with source.open('w',newline='',encoding='utf-8-sig') as out:
        writer=csv.writer(out)
        writer.writerow(['组','金额','备注'])
        for i in range(n):
            g=i%groups
            if i%131==32:
                blanks[g]+=1
                value=''
            else:
                k=(i*53+i//113)%257-128
                counts[g][k]+=1
                value=str(k/8)
            writer.writerow([f'组{g}',value,'行,中"文😀\n尾' if not i%211 else 'a'])
    return counts,blanks


def oracle(row, hist, missing, i):
    n=sum(hist.values())
    assert row['group']==f'组{i}' and row['count']==n and row['missing']==missing
    if not n:
        nulls = ('mean', 'min', 'max', 'median', 'p95', 'variance', 'stddev')
        assert row == dict(group=f'组{i}', count=0, missing=missing, sum=0,
                           **dict.fromkeys(nulls)), (i, row)
        return
    s=sum(x*freq for x,freq in hist.items())
    sq=sum(x*x*freq for x,freq in hist.items())

    def kth(k):
        for x in sorted(hist):
            if k<hist[x]:return x
            k-=hist[x]
        raise AssertionError(k)

    def percentile(p):
        k,r=divmod(p*(n-1),100)
        return (kth(k)*(100-r)+kth(k+1 if r else k)*r)/800

    variance=(n*sq-s*s)/(64*n*n)
    values=dict(sum=s/8,mean=s/(8*n),min=min(hist)/8,max=max(hist)/8,
                median=percentile(50),p95=percentile(95),variance=variance,stddev=math.sqrt(variance))
    assert set(row)==set(values)|{'group','count','missing'}
    for key,v in values.items():
        actual=row[key]
        if key in ('sum','median','min','max','mean'):
            assert actual==v,(i,key,actual,v)
        else:
            assert math.isclose(v,actual,rel_tol=2e-12,abs_tol=1e-12),(i,key,actual,v)


def measure(exe,root,n,g):
    source=root/'输入.csv'
    hist,blanks=generate(source,n,g)
    report=root/'分组.json'
    cmd=[exe,source,'--value','金额','--group','组','--format','json','-o',report]
    usage=root/'usage'
    if sys.platform=='darwin':cmd=['/usr/bin/time','-l','-o',usage,*cmd]
    elif sys.platform.startswith('linux'):cmd=['/usr/bin/time','-f','%M','-o',usage,*cmd]
    begin=time.perf_counter()
    checked(cmd,root,timeout=240)
    elapsed=time.perf_counter()-begin
    rss=None
    if sys.platform=='darwin':
        rss=next(int(x.split()[0]) for x in usage.read_text().splitlines() if 'maximum resident set size' in x)
    elif sys.platform.startswith('linux'):
        rss=int(usage.read_text().strip())*1024
    rows=json.loads(report.read_bytes())
    assert len(rows)==g
    for i,row in enumerate(rows): oracle(row,hist[i],blanks[i],i)
    print(json.dumps(dict(rows=n,groups=g,seconds=elapsed,rss_bytes=rss,checked=len(rows),input_bytes=source.stat().st_size,
                          output_bytes=report.stat().st_size,sha256=hashlib.sha256(report.read_bytes()).hexdigest())),flush=True)
    report.unlink()
    source.unlink()


def cancel(exe,root):
    if os.name=='nt':return
    source=root/'cancel.csv'
    with source.open('wb') as out:
        out.write(b'g,v\n')
        for _ in range(100):out.write(b'name,4\n'*10000)
    for sig in (signal.SIGTERM,signal.SIGINT):
        p=subprocess.Popen([exe,source,'--value','v','--group','g','-o','partial'],cwd=root,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
        try:
            time.sleep(0.45)
            assert p.poll() is None
            p.send_signal(sig)
            data,err=p.communicate(timeout=5)
            assert p.returncode==-sig and not data and not err,(p.returncode,data,err)
        finally:
            if p.poll() is None:p.kill();p.wait()
        assert not (root/'partial').exists() and not list(root.glob('*.ku-??????'))
    print('PASS cancelled with SIGTERM and SIGINT, no partial file or temporary name',flush=True)


if __name__=='__main__':
    if not __debug__:
        raise SystemExit("CSV verification requires Python assertions")
    parser=argparse.ArgumentParser()
    parser.add_argument('program',type=Path)
    parser.add_argument('--classic',type=Path)
    parser.add_argument('--cases',nargs='+',default=['edges','stable','cancel','10000x17','10000x131','100000x17','1000000x17','1000000x1024','2000000x17'])
    args=parser.parse_args()
    csv.field_size_limit(262144)
    exe=args.program.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='csv 统计 ') as work:
        root=Path(work)
        for task in args.cases:
            if task=='edges':edges(exe,root,args.classic.resolve(strict=True) if args.classic else None)
            elif task=='stable':stable(exe,root)
            elif task=='cancel':cancel(exe,root)
            else:
                n,g=map(int,task.split('x'))
                assert 10000<=n<=3000000 and 1<=g<=1024
                measure(exe,root,n,g)
