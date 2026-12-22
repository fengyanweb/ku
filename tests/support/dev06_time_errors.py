"""Runtime failures, distinct from checker rejections. Verify Task failures without printing a partial value."""
import argparse
from pathlib import Path
import tempfile, subprocess, json, hashlib, os

parser=argparse.ArgumentParser()
parser.add_argument("ku",type=Path)
parser.add_argument("--native-only", action="store_true")
args=parser.parse_args()
cli=args.ku.resolve(strict=True)
assert __debug__
os.umask(0o077)

overflow="time calculation overflow"
range_error="time millis outside supported range"
cases={
    "unix_pos":("time.millis(time.from_unix(9223372036854776))",overflow),
    "unix_neg":("time.millis(time.from_unix(-9223372036854776))",overflow),
    "ms_pos":("time.unix(time.from_millis(8210266876800000))",range_error),
    "ms_neg":("time.unix(time.from_millis(-8334601228800001))",range_error),
    "elapsed_underflow":("time.elapsed(time.from_unix(-9223372036854775))",overflow),
}
report={"ku":str(cli),"cli_sha":hashlib.sha256(cli.read_bytes()).hexdigest(),"runs":[]}
def observe(command,folder):
    return subprocess.run(command,cwd=folder,stdin=subprocess.DEVNULL,capture_output=True,text=True,timeout=75)
def require(command,folder):
    result=observe(command,folder)
    assert not result.returncode,(command,result.returncode,result.stderr[:800])

with tempfile.TemporaryDirectory(prefix="time-cases-") as tmp:
    for name,(expr,msg) in cases.items():
        folder=Path(tmp)/name
        folder.mkdir()
        source=folder/"main.ku"
        source.write_text('import {time} from "std"\nasync fn main(): null! {\n    line=" A\\n".trim()\n    time.sleep(1)?\n    println('+expr+')\n    println(line)\n    return ok(null)\n}\n')
        require([cli,'check',source],folder)
        for mode in (("native","release") if args.native_only else ("run","native","release","runner")):
            if mode=="run":
                command=[cli,'run',source]
            else:
                binary=folder/mode
                flags={'native':[], 'release':['--release'], 'runner':['--release','--backend','runner']}[mode]
                require([cli,"build",*flags,source,"-o",binary],folder)
                command=[binary]
            result=observe(command,folder)
            passed=result.returncode==1 and msg in result.stderr and not result.stdout
            row=dict(case=name,mode=mode,rc=result.returncode,ok=passed,
                     stderr=result.stderr[:512],stdout=result.stdout[:156])
            report['runs'].append(row)

            print(name,mode,row['rc'],passed,flush=True)
print(json.dumps(report,indent=2))
assert all(r["ok"] for r in report["runs"])
