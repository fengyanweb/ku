"""Check preflight rejection on a copy of a sealed Stage5 kit. No compilation."""
import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kit", type=Path)
    parser.add_argument("seal")
    args = parser.parse_args()
    script = Path(__file__).resolve().with_name("rebuild-family.sh")
    manifest = (args.kit / 'SHA256SUMS').read_bytes()
    if hashlib.sha256(manifest).hexdigest() != args.seal:
        raise ValueError("unrecognized kit")
    with tempfile.TemporaryDirectory(prefix="Ku family inputs ") as work:
        base = Path(work).resolve()
        kit = base / 'kit'
        shutil.copytree(args.kit, kit, symlinks=True)
        target = base / "output"
        binary = kit / 'stage5/bin/ku-stage5'

        def reject(reason, expected, out=target, seal=args.seal):
            p = subprocess.run(['/bin/sh', script, kit, out, seal],
                               stdin=subprocess.DEVNULL, capture_output=True, timeout=45)
            if not p.returncode or p.stdout or expected not in p.stderr:
                raise AssertionError((reason, p.returncode, p.stdout, p.stderr[:300]))
            if target.exists() or (out != target and out.exists() and list(out.iterdir())):
                raise AssertionError(('partial output', reason))
            print('rejected', reason)

        reject('wrong manifest digest', b"computed checksum did NOT match", seal=('0' if args.seal[0] != '0' else '1') + args.seal[1:])
        reject('malformed digest', b'invalid SHA-256', seal=args.seal[1:])
        reject('nested output', b'outside the source kit', out=kit / 'output')
        already = base / 'already'
        already.mkdir()
        reject('pre-existing output', b'need a new output', out=already)
        extra = kit / 'projects/extra.ku'
        extra.touch()
        reject('extra input', b'unexpected file')
        extra.unlink()
        saved = base / 'saved'
        binary.rename(saved)
        reject('missing input', b'unexpected file')
        binary.symlink_to(saved)
        reject('link', b'nonregular input')
        binary.unlink()
        binary.write_bytes(b'changed')
        reject('changed input', b"computed checksum did NOT match")
        binary.unlink()
        saved.rename(binary)
        binary.chmod(0o600)
        reject('missing execute permission', b'non-executable')
        for record in [manifest.splitlines(keepends=True)[0],
                       b'0' * 64 + b'  projects/../outside\n']:
            data = manifest + record
            (kit / 'SHA256SUMS').write_bytes(data)
            reject('invalid file inventory', b'invalid or duplicate input',
                   seal=hashlib.sha256(data).hexdigest())


if __name__ == '__main__':
    main()
