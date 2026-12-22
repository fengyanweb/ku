"""Full service frontend regression for the original project. Never serves HTTP."""
from hashlib import sha256
import subprocess as sp

APP = "852b427de933e872fdf0dea88aefd31d584e8317bab0b8ee9f222035cd16fb24"
TREE = "572cb8e2ac115c3474fba65cf7ed876a3ca5af41abdbe4acc765e905e22a2528"
BAD = (
    ("address: str): null!", "&address: str): null!", "service expected owned parameter"),
    ("message: str): str!", "&message: str): str!", "service expected owned parameter"),
    ("async fn read_task(req:", "async fn read_task(&req:", "service expected owned request"),
    ("app.listen(address)?", "app.listen(conninfo)?", "service unexpected binding"),
    ("app.listen(address)?", "app.listen(address)", "service expected unary node"),
    ("serve(conninfo, address)?", "serve(address, conninfo)?", "service unexpected binding"),
    ("fail message\n    }", "fail path\n    }", "service unexpected binding"),
    ('if (text == "")', 'if (text != "")', "service empty comparison"),
    ("string.trim(fs.read(path)?)", "string.trim(fs.read(message)?)", "service unexpected binding"),
    ("string.trim(fs.read(path)?)", "string.trim(fs.read(path))", "service expected unary node"),
    ("string.trim(fs.read(path)?)", "string.upper(fs.read(path)?)", "service expected method"),
    ("app.listen(address)?", "app.listen(address)?\n    app.listen(address)?", "service route arity"),
    ('app.get("/tasks/{id}", read_task)', 'app.get("/tasks/{id}", unknown)', "service unbound async handler"),
    ('app.post("/tasks",', 'app.post(address,', "service expected static route"),
    ('app.get("/tasks/{id}",', 'app.delete("/tasks/{id}",', "service unsupported HTTP method"),
    ('app = http.service()', 'app = self.service()', "service shadowed namespace"),
    ('app = http.service()', 'app = http.service(1)', "service method arity"),
    ('address = read_config("http.addr",', 'address = read_config(conninfo,', "service expected configuration literals"),
)


def require(cond, why):
    if not cond:
        raise ValueError(why)


def digest(data):
    return sha256(data).hexdigest()


def execute(cwd, exe, expected=None):
    r = sp.run([exe], cwd=cwd, capture_output=True, stdin=sp.DEVNULL, timeout=60,
               env={"HOME": str(cwd), "TMPDIR": str(cwd), "LC_ALL":"C", "PATH": str(cwd / "empty")})
    if expected:
        require(r.returncode == 1 and not r.stdout and expected.encode() in r.stderr,
                (exe.name, expected, r.returncode, r.stderr[:220], len(r.stdout)))
        return r.stderr.decode().strip()
    require(not r.returncode and not r.stderr and r.stdout, (exe.name, r.returncode, r.stderr[:220]))
    return r.stdout


def replace_once(data, old, new):
    require(data.count(old)==1, old)
    return data.replace(old, new, 1)


def encoded(value):
    return (",".join(str(v) for v in value.encode()) + ",0}").encode()
