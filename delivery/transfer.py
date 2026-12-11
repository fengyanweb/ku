from pathlib import Path
import importlib.util, os, sys
repo, target, sealed = Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3])
assert target in ('x86_64-pc-windows-gnu', 'x86_64-pc-windows-msvc', 'x86_64-unknown-linux-gnu','x86_64-unknown-linux-gnu-rust-example')
spec = importlib.util.spec_from_file_location('transfer', repo/'.github/scripts/release-transfer.py')
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
run_id = os.environ['GITHUB_RUN_ID']
expected = module.identity(os.environ['GITHUB_REPOSITORY'], 'ku-v0.0.21-candidate-249dbaac7c05-rg-'+run_id, '0.0.21', os.environ['PRODUCT'], run_id)
metadata = module.release(expected)
assert sealed.name == target + '.cms' and 1 <= sealed.stat().st_size <= 1024**3
assert not any(a['name'] == sealed.name for a in metadata.get('assets', []))
module.gh(['release','upload',expected['tag'],'--repo',expected['repository'],str(sealed)])
module.release(expected)
