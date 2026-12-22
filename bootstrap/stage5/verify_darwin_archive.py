"""Build and run the unmodified devtools parent twice with different scratch paths."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--stage', required=True, type=Path)
    parser.add_argument('--root', default=Path(__file__).resolve().parents[2], type=Path)
    parser.add_argument('--helpers', default=Path(__file__).resolve().parent, type=Path)
    parser.add_argument('--out', type=Path, required=True)
    opts = parser.parse_args()
    require(sys.platform == 'darwin' and platform.machine() == 'arm64', 'Apple Silicon only')
    sys.path.insert(0, str(opts.helpers.resolve(strict=True)))
    import verify_compat as v
    v.ROOT = opts.root.resolve(strict=True)
    case = next(job for job in v.examples() if job[0] == 'apps/devtools/src/main.ku')
    tools = opts.stage.resolve(strict=True) / 'bin'
    require(os.environ.get('CARGO_NET_OFFLINE') == 'true', 'use offline build')
    out = opts.out.absolute()
    out.mkdir(mode=0o700)
    rows = []
    for index in range(2):
        folder = out / ('map-' + str(index))
        folder.mkdir()
        # The comma must never be split by the compiler driver.
        with tempfile.TemporaryDirectory(dir=folder, prefix='输出, a b-') as scratch:
            os.environ['TMPDIR'] = scratch
            row = v.measure_example(tools, case, folder)
            (folder / 'row.json').write_text(json.dumps(row, ensure_ascii=False, indent=2))
            require(v.outcome(row) == 'matched' and row['exec'] == 0 and
                    row['stdout'] == row['child_expected'], row.get('diagnostic', row.get('failure')))
            require(not any(Path(scratch).iterdir()), 'temporary build tree leaked')
            app = folder / 'app'
            subprocess.run(['/usr/bin/codesign', '--verify', '--strict', app], check=True, timeout=15)
            blob = app.read_bytes()
            require(sha256(blob).hexdigest() == row['binary'], 'app changed')
            require(os.fsencode(scratch) not in blob and not re.search(rb'\.ku-[A-Za-z0-9]{6}/out/rust-target/',blob),
                    'private path in debug metadata')
            rows.append(row)
    for key in ('inputs', 'binary', 'ir', 'units', 'child_binary', 'child_source'):
        require(rows[0][key] == rows[1][key], 'mismatch ' + key)
    require(rows[0]['child_text'] != rows[1]['child_text'], 'child not independently exercised')
    print('independent devtools builds', rows[0]['binary'], rows[0]['child_binary'])


if __name__ == '__main__':
    main()
