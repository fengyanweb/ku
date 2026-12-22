"""Two independent assertions on the same declared IR.

The unmodified full service checks moves before it checks bindings. Require
both layers to reject every invalid program, including the more specific
ownership diagnosis. Preserve verify_entry.BAD verbatim for the entry pass.
"""
from pathlib import Path
import argparse
import json
import shutil
import sys

sys.dont_write_bytecode = True
from entry_fixtures import APP, BAD, TREE, digest, encoded, execute, replace_once, require

def main():
    cli = argparse.ArgumentParser()
    for name in ('flow','source','full','entry','runtime','reference'):
        cli.add_argument('--'+name,type=lambda s: Path(s).resolve(strict=True),required=True)
    cli.add_argument('--out',type=Path,required=True)
    args = cli.parse_args()
    root = args.out.absolute()
    root.mkdir(mode=0o700)
    (root/'empty').mkdir()
    (root/'mode').write_text('declared')
    shutil.copytree(args.runtime, root/'runtime')
    source = args.source.read_bytes()
    require(digest(source)==APP,'application')
    initial = {k:digest(getattr(args,k).read_bytes()) for k in ('flow','source','full','entry','reference')}
    def stage(text):
        (root/'module.ku').write_bytes(text)
        data=execute(root,args.flow)
        (root/'declared.ir').write_bytes(data)
        return digest(data)
    def accepted():
        require(stage(source)==TREE,'changed original declaration tree')
        body=execute(root,args.entry)
        complete=execute(root,args.full)
        require(body.strip() in complete and complete==args.reference.read_bytes(),'entry or C drift')
        return digest(body)
    stamp=accepted()
    alternate=source.decode().replace("read_config","read_options").replace("frontend_html","view")
    for old,new in [('"/tasks/{id}"','"/jobs/{id}"'),('"db.conn"','"配置 文件"'),
                    ('"http.addr"','"端口.txt"'),('max_waiters: 8','max_waiters: 13')]:
        alternate=replace_once(alternate,old,new)
    require(stage(alternate.encode())!=TREE,"variant unchanged")
    changed=execute(root,args.full)
    require(execute(root,args.entry).strip() in changed,"changed entry not in service")
    require(changed!=args.reference.read_bytes() and b"INT64_C(13)" in changed,"changed pool")
    for item in ("/jobs/{id}", "配置 文件", "端口.txt"):
        require(encoded(item) in changed and encoded(item) not in args.reference.read_bytes(), item)
    rows=[]
    for old,new,reason in BAD:
        ir=stage(replace_once(source.decode(),old,new).encode())
        require(ir!=TREE,'mutation was lost')
        integrated='pg use after parameter move' if new=='app.listen(conninfo)?' else reason
        row={'edit':new,'ir':ir}
        for tool,diagnostic in ((args.entry,reason),(args.full,integrated)):
            label='entry' if tool==args.entry else 'service'
            try:
                row[label]=execute(root,tool,diagnostic)
            except ValueError as err:
                row[label+'_error']=str(err)
        rows.append(row)
        print(row.get('entry_error',''),row.get('service_error',''),new,flush=True)
    (root/'checks.json').write_text(json.dumps(dict(initial=initial,variant=digest(changed),checks=rows),indent=2)+'\n')
    require(stamp==accepted(),'post-error result drift')
    require(all(digest(getattr(args,k).read_bytes())==v for k,v in initial.items()),'fixture drift')
    require(len(rows)==18 and all('entry' in row and 'service' in row for row in rows),'diagnostic mismatch')
    print('verified 18 entry errors, 18 service errors, recovery and generated C')

if __name__=='__main__':
    main()
