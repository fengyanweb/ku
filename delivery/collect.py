"""Retrieve and verify this run's sealed files. A partial run can be collected one target at a time."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import shutil
import subprocess
import tarfile
from tempfile import TemporaryDirectory

PRODUCT = '249dbaac7c057cfd22ebf2f9b23f6e9681d44592'
REPO = 'fengyanweb/ku'
TARGETS = {'x86_64-unknown-linux-gnu': 'ku-0.0.21-linux-x64-gnu.tar.gz', 'x86_64-pc-windows-msvc': 'ku-0.0.21-windows-x64-msvc.zip','x86_64-pc-windows-gnu': 'ku-0.0.21-windows-x64-gnu.zip'}

def hash_file(path):
    digest = hashlib.sha256()
    with path.open('rb') as f:
        for chunk in iter(lambda:f.read(1048576),b''):
            digest.update(chunk)
    return digest.hexdigest()

def main():
    p = argparse.ArgumentParser()
    p.add_argument('--product-repo', type=Path, required=True)
    p.add_argument('--run', required=True)
    p.add_argument('--target', choices=TARGETS)
    p.add_argument('--output', type=Path, required=True)
    p.add_argument('--key', type=Path)
    p.add_argument('--delete-owned-draft', action='store_true')
    opts = p.parse_args()
    spec = importlib.util.spec_from_file_location('transfer',opts.product_repo/'.github/scripts/release-transfer.py')
    transfer = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(transfer)
    tag = 'ku-v0.0.21-candidate-249dbaac7c05-rg-'+opts.run
    identity = transfer.identity(REPO,tag,'0.0.21',PRODUCT,opts.run)
    metadata = transfer.release(identity)
    if opts.delete_owned_draft:
        assert set(a['name'] for a in metadata['assets']) <= {k+'.cms' for k in TARGETS} | {'x86_64-unknown-linux-gnu-rust-example.cms'}
        response = json.loads(transfer.gh(['api','--paginate', f'repos/{REPO}/releases?per_page=100']))
        drafts = [r for r in response if r['tag_name']==tag and r['draft'] and r['target_commitish']==PRODUCT]
        assert len(drafts) == 1 and transfer.marker(identity) in drafts[0]['body']
        transfer.gh(['api','-X','DELETE',f"repos/{REPO}/releases/{drafts[0]['id']}"])
        print(json.dumps({'deleted_owned_draft':drafts[0]['id'],'tag':tag,'run':opts.run}))
        return
    assert opts.target and opts.key and opts.key.is_file()
    target = opts.target
    asset = target + '.cms'
    archive = TARGETS[target]
    remote = [a for a in metadata['assets'] if a['name']==asset]
    assert len(remote)==1
    allowed={archive,archive+'.install.json',archive+'.manifest.json'}
    opts.output.mkdir(parents=True,exist_ok=True)
    with TemporaryDirectory(dir=opts.output.parent) as tmp:
        work=Path(tmp)
        subprocess.run(["gh","release","download",tag,"--repo",REPO,"--pattern",asset,"--dir",str(work)], check=True, timeout=900, stdin=subprocess.DEVNULL)
        sealed=work/asset
        assert sealed.stat().st_size==remote[0]['size']
        if remote[0].get('digest'):
            assert 'sha256:'+hash_file(sealed)==remote[0]['digest']
        plain=work/'payload.tar.gz'
        subprocess.run(['openssl','cms','-decrypt','-binary','-inform','DER','-inkey',str(opts.key),'-in',str(sealed),'-out',str(plain)],check=True,timeout=90)
        seen=set()
        with tarfile.open(plain,'r:gz') as f:
            for row in f:
                if row.isdir() and row.name in ('.','./'):continue
                name=row.name.removeprefix('./')
                assert row.isreg() and name in allowed and name not in seen and 0<row.size<512*1024**2
                with f.extractfile(row) as src,(work/name).open('xb') as out:shutil.copyfileobj(src,out)
                seen.add(name)
        assert allowed==seen
        m=json.loads((work/(archive+'.manifest.json')).read_bytes())
        r=json.loads((work/(archive+'.install.json')).read_bytes())
        assert m['source_commit']==r['source_commit']==PRODUCT and m['target']==r['target']==target
        assert m['sha256']==r['sha256']==hash_file(work/archive) and m['bundle_id']==r['bundle_id']
        assert m['entry_count']==r['verified_entries'] and r['foreign_interop']
        for name in allowed:
            dest=opts.output/name
            if dest.exists():
                assert hash_file(dest)==hash_file(work/name)
            else:shutil.copyfile(work/name,dest)
        print(json.dumps(r,ensure_ascii=False))

if __name__=='__main__':main()
