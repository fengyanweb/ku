"""Exercise production Task cancellation and rejected text/array allocations.
Instrumentation is confined to a disposable translation unit.
"""

import os
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile

TOOLS = runpy.run_path(str(Path(__file__).with_name('dev06_ownership.py')))
once = TOOLS['once']
SOURCE = '''async fn main():null! {
    xs = " 甲 , a乙 , 丁 ".split(",")
    ys = xs.map(fn(x:str):str { return x.trim().upper() })
    rows = ys.map(fn(x:str):[str] { return x.split("!") })
    clean = rows.map(fn(r:[str]):str { return r.join("+") })
    println(clean.join("/"))
    println(xs.join("|"))
    return ok(null)
}
'''
EXPECTED = '甲/A乙/丁\n 甲 | a乙 | 丁 \n'.encode()


def instrument(native, expected_stores=3):
    text = TOOLS['instrument'](native)
    # In addition to the sync bridge's pre-allocation rejection, inject
    # malloc failures *after* the Task driver reserved destination storage.
    for helper, amount in [('allocate_array', 'bytes'), ('clone_string', 'capacity'),
                           ('concat_string', 'capacity')]:
        start = text.index('static uint32_t ku_task_host_' + helper + '(')
        end = text.index('\n}', start)
        alloc = f'malloc({amount})'
        text = (text[:start] + once(text[start:end], alloc, f'(++charged==reject_at ? NULL : {alloc})')
                + text[end:])
    text = once(text, 'static unsigned charged, reject_at;',
                'static unsigned charged, reject_at, appended, abort_after, abort_reason;')
    # Cancel after the indicated managed-element move. The actual task
    # driver observes it at its ordinary suspension point, never via a test
    # goto or a direct drop call. Its root owner must still return all bytes.
    text, stores = re.subn(r'(?m)^  [^\n;]+\.data\[[^\n;]+\.len\+\+\]=[^\n;]+;$',
                           r'''\g<0>
  if (++appended == abort_after) {
    KuTaskAdapterHostV1* host=(KuTaskAdapterHostV1*)clock->host;
    uint32_t rc=ku_task_driver_cancel_bound(host->ticket,abort_reason,
        ku_task_host_deadline(host,UINT64_MAX,1));
    CHECK(rc==KU_TASK_CONTROL_OK || rc==KU_TASK_CONTROL_PENDING);
  }''', text)
    assert stores == expected_stores, stores
    text = once(text, 'CHECK(argc==2);', '''CHECK(argc==2 || argc==4);
  if (argc==4) {
    abort_after=(unsigned)atoi(argv[2]);
    abort_reason=atoi(argv[3]) ? KU_TASK_CONTROL_TIMED_OUT : KU_TASK_CONTROL_CANCELLED;
  }''')
    return once(text, 'CHECK(reject_at ?', '''if (abort_after) CHECK(rc!=0 && appended==abort_after);
  else CHECK(reject_at ?''')


def main(source=SOURCE, expected=EXPECTED, stores=3, aborts=(1, 2, 4, 5, 7, 8)):
    ku = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='ku-map-') as directory:
        root = Path(directory)

        def run(*args):
            result = subprocess.run(args, cwd=root, capture_output=True, timeout=60,
                                    stdin=subprocess.DEVNULL, env=dict(os.environ,
                                    ASAN_OPTIONS='halt_on_error=1', UBSAN_OPTIONS='halt_on_error=1'))
            assert result.returncode == 0, (args, result.returncode, result.stderr[-1500:])
            assert not re.search(rb'Sanitizer|runtime error:', result.stderr), result.stderr
            return result

        (root / 'main.ku').write_text(source, encoding='utf-8')
        assert run(ku, 'run', 'main.ku').stdout == expected
        run(ku, 'build', '--native', 'main.ku')
        text = instrument((root / 'main.c').read_text(), stores)
        (root / 'gate.c').write_text(text)
        for flags in [['-O2'], ['-O1', '-fsanitize=address,undefined',
                                '-fno-sanitize-recover=all', '-fno-omit-frame-pointer']]:
            run('cc', '-std=c11', *flags, 'gate.c', '-lm', '-o', 'gate')
            normal = run('./gate', '0')
            assert normal.stdout.startswith(expected) and not normal.stderr, normal
            count = int(re.fullmatch(rb'FINISHED (\d+)\n', normal.stdout[len(expected):])[1])
            assert 10 <= count < 128, count
            for index in range(1, count + 1):
                failure = run('./gate', str(index))
                assert b'FINISHED ' in failure.stdout and failure.stderr, (index, failure)
            for index in aborts:
                for timed, message in enumerate([b'task cancelled', b'task timed out']):
                    cancelled = run('./gate', '0', str(index), str(timed))
                    assert cancelled.stderr.strip() == message, (index, timed, cancelled)
            print('PASS', flags, count, 'rejections,', len(aborts), 'cancellations,',
                  len(aborts), 'timeouts, balanced ledger',
                  flush=True)


if __name__ == '__main__':
    main()
