"""Verify the installation boundary with a local compiler and fake receipts."""
import json
from hashlib import sha256
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from install import checked_tools


def main():
    with tempfile.TemporaryDirectory() as td:
        root = Path(td).resolve()
        cc = root / 'cc'
        cc.symlink_to(shutil.which('cc'))
        inputs = root / 'inputs.json'
        expected = dict(source_commit='test', ku_sha256='ku', c_compiler=str(cc),
                        c_target=subprocess.check_output([cc, '-dumpmachine'], text=True).strip(),
                        c_version_sha256=sha256(subprocess.check_output([cc, '--version'])).hexdigest(),
                        sanitizers='required', provider_limit=900)
        inputs.write_text(json.dumps(expected))
        assert checked_tools(root, expected, str(cc)) == str(cc)
        for field in expected:
            wrong = dict(expected, **{field: 'mismatch'})
            for reported in (expected, wrong):
                inputs.write_text(json.dumps(wrong))
                if reported is wrong and not field.startswith('c_'):
                    continue
                with patch('install.subprocess.check_output', wraps=subprocess.check_output) as run:
                    try:
                        checked_tools(root, reported, str(cc))
                    except ValueError:
                        if reported is expected or field == 'c_compiler':
                            run.assert_not_called()
                        continue
                    raise AssertionError(f'accepted inconsistent tool or input {field}')
    print('Tool selection, symlink, receipt and target checks passed')


if __name__ == '__main__':
    main()
