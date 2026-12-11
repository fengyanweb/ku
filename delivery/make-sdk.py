from pathlib import Path
import os, shutil, sys, subprocess
base, repo, target, out = Path(__file__).resolve().parent, Path(sys.argv[1]).resolve(), sys.argv[2], Path(sys.argv[3]).resolve()
tool = '1.99.1-' + target
def step(args):
    subprocess.run([str(arg) for arg in args],cwd=repo,check=True,timeout=1500)
step(['rustup','toolchain','install',tool,'--profile','minimal','--no-self-update'])
step(['cargo','+'+tool,'fetch','--locked','--target',target])
step([sys.executable,'-B',repo/'scripts/install-runtime-from-source.py','--prefix',out,'--jobs','3','--rust-host',target])
for name in ['build-native-calendar.py','build-native-http-client.py']:
    shutil.copyfile(base/name,repo/'.github/scripts'/name)
for script, folder in [('build-native-calendar.py','native-calendar'),('build-native-http-client.py','native-http')]:
    step([sys.executable,'-B',repo/'.github/scripts'/script,'--target',target,'--output',out/folder/'v1'/target,'--target-dir',out.parent/'pack-cargo'])
step(['pwsh','-NoLogo','-NoProfile','-NonInteractive','-File',repo/'scripts/build-native-tls-pack.ps1','-Target',target,'-OutputRoot',out/'native-tls'/'v1'])
