"""Keep a privately tested moved Rust app as a host-only smoke fixture."""
import hashlib, os, sys, tempfile, tarfile
from pathlib import Path
repo, ku, out = [Path(x).resolve() for x in sys.argv[1:]]
sys.path.insert(0, str(repo / 'tests/acceptance'))
import foreign_interop as test
with tempfile.TemporaryDirectory() as temp:
    work = Path(temp)
    project = work / 'project'
    env = dict(os.environ, CARGO_NET_OFFLINE='true')
    test.init(ku, project, '''import { Count } from "@rust_text/api"
fn main(): null! {
    println(Count("小明🙂", 10)?)
    return ok(null)
}
''')
    test.rust_package(project)
    test.run([ku, 'i', './vendor/rust_text'], project, env)
    test.run([ku, 'build', '--offline', '--locked', '--release', '-o', project / 'dist' / 'rust-consumer'], project, env)
    d = work / 'moved'
    (project / 'dist').rename(d)
    project.rename(work / 'unavailable')
    assert test.run([d / 'rust-consumer'], work, dict(env,PATH='/nonexistent'))[0].strip() == '3'
    assert (d / 'ku-runtime.d').is_dir()
    with tarfile.open(out / 'private-baota-rust-smoke.tar.gz','w:gz') as f:
        f.add(d, arcname='moved')
