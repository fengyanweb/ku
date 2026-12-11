import importlib.util,os,sys
from pathlib import Path
spec=importlib.util.spec_from_file_location('transfer',Path(sys.argv[1])/'.github/scripts/release-transfer.py')
t=importlib.util.module_from_spec(spec)
spec.loader.exec_module(t)
original=sys.argv[2]
expected=t.identity(os.environ['GITHUB_REPOSITORY'],'ku-v0.0.21-candidate-249dbaac7c05-rg-'+original,'0.0.21',os.environ['PRODUCT'],original)
metadata=t.release(expected)
rows={r['name']:r['digest'] for r in metadata['assets']}
assert rows[os.environ['FINAL']]=='sha256:'+os.environ['FINAL_SHA']
if len(sys.argv)>3:
    sealed=Path(sys.argv[3])
    assert sealed.name=='x86_64-unknown-linux-gnu-rust-example.cms' and sealed.name not in rows and sealed.stat().st_size<20*1024**2
    t.gh(['release','upload',expected['tag'],'--repo',expected['repository'],str(sealed)])
    t.release(expected)
