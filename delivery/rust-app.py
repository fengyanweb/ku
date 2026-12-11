"""Keep a privately tested moved Rust app as a host-only smoke fixture."""
import hashlib, json, os, sys, tempfile, tarfile
from pathlib import Path
repo, ku, out, manifest = [Path(x).resolve() for x in sys.argv[1:]]
release = json.loads(manifest.read_bytes())
assert hashlib.sha256(ku.read_bytes()).hexdigest() == release["cli_sha256"]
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
    test.run([ku, 'build', '--offline', '--release', '-o', project / 'dist' / 'rust-consumer'], project, env)
    d = work / 'moved'
    (project / 'dist').rename(d)
    project.rename(work / 'unavailable')
    assert test.run([d / 'rust-consumer'], work, dict(env,PATH='/nonexistent'))[0].strip() == '3'
    assert (d / 'ku-runtime.d').is_dir()
    with tarfile.open(out / 'private-baota-rust-smoke.tar.gz','w:gz') as f:
        files = {}
        for member in sorted(d.rglob('*')):
            assert not member.is_symlink()
            if member.is_file():
                name = 'moved/' + member.relative_to(d).as_posix()
                f.add(member, arcname=name, recursive=False)
                files[name] = hashlib.sha256(member.read_bytes()).hexdigest()
    record = {k:release[k] for k in ('source_commit','target','cli_sha256','bundle_id')}
    record['sdk_archive_sha256'] = release['sha256']
    record['archive_sha256'] = hashlib.sha256((out/'private-baota-rust-smoke.tar.gz').read_bytes()).hexdigest()
    record['app_sha256'] = files['moved/rust-consumer']
    record['files'] = files
    record['expect_stdout'] = '3\n'
    (out/'private-baota-rust-smoke.json').write_text(json.dumps(record, indent=2)+'\n')
