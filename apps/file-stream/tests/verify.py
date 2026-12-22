"""Standalone offline author and consumer test, using only disposable inputs."""
import csv
import io
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

LIB = Path(__file__).resolve().parents[1]


def main(ku, root):
    def run(*cmd, success=True):
        r = subprocess.run(cmd, cwd=root, stdin=subprocess.DEVNULL,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=90)
        if (r.returncode == 0) != success or (not success and (r.returncode != 1 or not r.stderr)):
            raise RuntimeError((cmd, r.returncode, r.stdout[-400:], r.stderr[-1400:]))
        return r.stdout
    for directory, name in [(LIB, 'fileblock'), (LIB.parent/'kit', 'kit')]:
        src = root/name
        src.mkdir()
        shutil.copyfile(directory/'ku.mod', src/'ku.mod')
        shutil.copytree(directory/'src', src/'src')
    (root/'src').mkdir()
    shutil.copyfile(LIB/'tests/scan.ku', root/'src/main.ku')
    (root/'ku.mod').write_text('name = "scan"\nversion = "0.1.0"\nroot = "src"\nmain = "main.ku"\n')
    for dep in ('kit', 'fileblock'):
        run(ku, 'i', './'+dep)
    run(ku, 'check','--locked')
    binpath = root/'src'/('scan.exe' if os.name=='nt' else 'scan')
    run(ku, 'build','--release','--offline','-o',binpath)
    # The standalone program may be relocated with its own native runtime.
    out = root/'tools'
    out.mkdir()
    exe = out/binpath.name
    binpath.rename(exe)
    (binpath.parent/'ku-runtime.d').rename(out/'ku-runtime.d')
    data = root/'一 份表.csv'
    for count in (0, 1, 76001):
        text = io.StringIO(newline='')
        csv.writer(text).writerows(('测,"试"\r\n🙂', i%11-4) for i in range(count))
        data.write_bytes(text.getvalue().encode())
        if count>1:
            assert data.stat().st_size>1000000
        expected=sum(i%11-4 for i in range(count))
        assert run(exe,data,'csv') == f'{count}\n{expected}\n'.encode()
        assert run(exe,data,'lines') == f'{count*2}\n0\n'.encode()
    data.write_bytes(b'a,2\n'+b'x'*65529+b',5\r\nz,7')
    assert run(exe,data,'csv') == b'3\n14\n'
    # CR at the last available byte may be a complete terminator or half of CRLF.
    data.write_bytes(b'x'*65533+b',4\rz,7')
    assert run(exe,data,'csv') == b'2\n11\n'
    data.write_bytes(b'x'*65533+b',4\r\nz,7')
    assert not run(exe,data,'csv',success=False)
    for raw in (b'a,1\nb,', b'"unterminated,1', b'\xff,1', b'a\0b,1', b'x'*65537+b',2\n'):
        data.write_bytes(raw)
        assert not run(exe,data,'csv',success=False)
    run(exe,root,'lines',success=False)
    if os.name!='nt':
        link=root/'link'
        link.symlink_to(data)
        run(exe,link,'csv',success=False)
    print('PASS moved native reader, 76001 CSV records, 152002 lines, CRLF cut, invalid and oversized input')


if __name__ == '__main__':
    with TemporaryDirectory(prefix='ku blocks ') as tmp:
        main(Path(sys.argv[1]).resolve(strict=True), Path(tmp).resolve())
