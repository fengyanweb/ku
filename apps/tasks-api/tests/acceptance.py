#!/usr/bin/env python3
"""POSIX native acceptance in an owned, temporary PostgreSQL cluster."""
import argparse
import contextlib
import hashlib
import http.client
import json
import os
import re
from pathlib import Path
import secrets
import shutil
import signal
import socket
import struct
import subprocess as sp
import sys
import tempfile
import time

APP = Path(__file__).resolve().parents[1]
HOST = "127.0.0.1"


def port():
    with socket.socket() as sock:
        sock.bind((HOST, 0))
        return sock.getsockname()[1]


def until(read, ready, seconds=4):
    deadline = time.monotonic() + seconds
    for _ in range(500):
        value = read()
        if ready(value):
            return value
        if time.monotonic() >= deadline:
            break
        time.sleep(0.01)
    raise TimeoutError(f"condition not met in {seconds}s")


@contextlib.contextmanager
def owned(command, root, env, log, stop=signal.SIGTERM):
    with (root / log).open("wb") as stream:
        child = sp.Popen(command, cwd=root, env=env, stdin=sp.DEVNULL,
                         stdout=stream, stderr=sp.STDOUT)
    try:
        yield child
    finally:
        if child.poll() is None:
            child.send_signal(stop)
            try:
                child.wait(timeout=5)
            except sp.TimeoutExpired:
                child.kill()
                child.wait(timeout=3)
                raise


def command(args, root, env, data=None, timeout=10):
    result = sp.run(args, cwd=root, env=env, text=True, input=data,
                    stdout=sp.PIPE, check=True, timeout=timeout)
    return result.stdout.strip()


def build(args, root, env):
    bindir = Path(command([args.pg_config, "--bindir"], root, env))
    libdir = Path(command([args.pg_config, "--libdir"], root, env))
    library = "libpq.dylib" if sys.platform == "darwin" else "libpq.so"
    (root / "lib").mkdir()
    (root / "lib" / library).symlink_to((libdir / library).resolve(strict=True))
    env["KU_PG_LIB"] = str(root / "lib")
    shutil.copytree(APP / "src", root / "src")
    shutil.copyfile(APP / "ku.mod", root / "ku.mod")
    print(command([args.ku, "--version"], root, env), flush=True)
    print(command([args.pg_config, "--version"], root, env), flush=True)
    print(command([args.ku, "check"], root, env), flush=True)
    binary = root / "tasks-api"
    # Ku resolves std.fs paths relative to the source directory as located
    # from the build output. Build next to main.ku, then move only the binary.
    output = root / "src" / binary.name
    command([args.ku, "build", "--backend", "c", "--release", "-o", output],
            root, env, timeout=90)
    output.rename(binary)
    shutil.rmtree(root / "src")
    (root / "ku.mod").unlink()
    print("native release", hashlib.sha256(binary.read_bytes()).hexdigest(), flush=True)
    return bindir, binary


@contextlib.contextmanager
def cluster(root, env, bindir):
    data = root / "data"
    password = secrets.token_hex(24)
    account = secrets.token_hex(24)
    pwfile = root / "init-password"
    pwfile.write_text(password + "\n")
    command([bindir / "initdb", "-D", data, "-U", "fixture", "--pwfile", pwfile,
             "--auth-local=reject", "--auth-host=scram-sha-256", "--encoding=UTF8",
             "--locale=C", "--no-instructions", "--no-sync"], root, env, timeout=25)
    pwfile.unlink()
    pgport = port()
    postgres = [bindir / "postgres", "-D", data, "-h", HOST, "-p", str(pgport),
                "-c", "unix_socket_directories=", "-c", "shared_buffers=8MB",
                "-c", "max_connections=16", "-c", "max_parallel_workers=0"]
    psql = [bindir / "psql", "-XqAtw", "-v", "ON_ERROR_STOP=1", "-h", HOST,
            "-p", str(pgport), "-d", "postgres", "-U", "fixture"]
    admin = dict(env, PGPASSWORD=password, PGCONNECT_TIMEOUT="2")
    def sql(statement):
        return command(psql, root, admin, statement, timeout=4)

    with owned(postgres, root, env, "postgres.log", signal.SIGINT) as pg:
        def ready():
            if pg.poll() is not None:
                raise RuntimeError(f"private PostgreSQL startup failed ({pg.returncode})")
            pid = data / "postmaster.pid"
            lines = pid.read_text().splitlines() if pid.exists() else []
            return len(lines) >= 8 and lines[0] == str(pg.pid) and lines[7].strip() == "ready"

        until(ready, bool, 10)
        assert Path(sql("SHOW data_directory;")).samefile(data)
        sql((APP / "001_schema.sql").read_text())
        sql(f"""
            CREATE ROLE work LOGIN PASSWORD '{account}' CONNECTION LIMIT 6;
            ALTER ROLE work SET statement_timeout = '2500ms';
            ALTER ROLE work SET log_statement = 'all';
            GRANT USAGE ON SCHEMA tasks_api TO work;
            GRANT INSERT, SELECT ON tasks_api.receipts TO work;
            GRANT INSERT, SELECT, UPDATE, DELETE ON tasks_api.tasks TO work;
        """)
        dsn = (f"hostaddr={HOST} port={pgport} dbname=postgres user=work password={account} "
               "application_name=tasks_accept sslmode=disable gssencmode=disable")
        (root / "db.conn").write_text(dsn)
        yield sql, psql, admin


class Api:
    def __init__(self, number, token):
        self.number = number
        self.token = token

    def send(self, method, path, data=None, control=False):
        conn = http.client.HTTPConnection(HOST, self.number, timeout=4)
        headers = {"Content-Type": "application/json"}
        if control:
            headers["X-Ku-Control-Token"] = self.token
        if data is not None and not isinstance(data, bytes):
            data = json.dumps(data, ensure_ascii=False).encode()
        try:
            conn.request(method, path, data, headers)
            return conn
        except BaseException:
            conn.close()
            raise

    def receive(self, conn, json_response=True):
        with contextlib.closing(conn):
            response = conn.getresponse()
            raw = response.read()
            if response.status == 204:
                assert not raw
                return 204, None
            if not json_response:
                return response.status, raw
            assert response.getheader("Content-Type", "").startswith("application/json"), response.status
            return response.status, json.loads(raw)

    def expect(self, method, path, status, data=None):
        actual, value = self.receive(self.send(method, path, data))
        assert actual == status, (method, path, status, actual, str(value)[:120])
        return value

    def metrics(self):
        status, raw = self.receive(self.send("GET", "/__ku/metrics", control=True), False)
        assert status == 200
        return json.loads(raw)


def crud(api, sql):
    call = api.expect
    assert call("GET", "/tasks", 200) == {"items": []}
    for suffix in ("/0", "/01", "/-1", "/1e1", "/1.0", "/9223372036854775808",
                   "?limit=0", "?limit=51", "?limit=01", "?after=-1", "?after=1%20"):
        call("GET", "/tasks" + suffix, 400)
    call("GET", "/tasks/1", 404)
    call("PUT", "/tasks/1", 404, {"title": "absent", "version": 1})
    call("DELETE", "/tasks/1?version=1", 404)
    data = {"request_id": "r1", "title": "整理' 中文🙂\\\""}
    invalid = [b"{", b"[]", {}, {"title": "only"}, {"request_id": "only"}]
    for field, values in (("request_id", ("", None, "a\0b", 1, "x" * 129)),
                          ("title", ("", "   ", None, {}, "🙂" * 201, "a\0b")),
                          ("note", (1, False, {}, [], "x" * 2001, "a\0b"))):
        invalid.extend({**data, field: value} for value in values)
    for payload in invalid:
        assert call("POST", "/tasks", 400, payload) == {"error": "invalid_task"}
    assert api.receive(api.send("POST", "/tasks", b"x" * 16385), False)[0] == 413
    assert sql("SELECT count(*) FROM tasks_api.receipts;") == "0"
    first = call("POST", "/tasks", 201, data)
    assert first == {"id": first["id"], "title": data["title"], "note": None, "version": 1}
    route = f"/tasks/{first['id']}"
    assert call("GET", route, 200) == first
    assert call("POST", "/tasks", 200, dict(data, note=None)) == first
    for change in ({"title": "another"}, {"note": ""}):
        assert call("POST", "/tasks", 409, data | change) == {"error": "request_id_conflict"}

    edge = {"request_id": "e" * 128, "title": "🙂" * 200, "note": "b" * 2000}
    second = call("POST", "/tasks", 201, edge)
    assert second["title"] == edge["title"] and second["note"] == edge["note"]
    assert call("GET", "/tasks?limit=1", 200)["items"] == [first]
    assert call("GET", f"/tasks?after={first['id']}&limit=50", 200)["items"] == [second]
    assert call("GET", f"/tasks?after={second['id']}", 200)["items"] == []
    for version in (None, "1", True, 1.5, -1, 0):
        call("PUT", route, 400, {"version": version, "title": "change"})
    change = {"version": 1, "title": "改名", "note": "第一行\n第二行'🙂"}
    edited = call("PUT", route, 200, change)
    assert edited == change | {"id": first["id"], "version": 2}
    assert call("GET", route, 200) == edited
    assert call("PUT", route, 409, change) == {"error": "version_conflict"}
    call("DELETE", route, 400)
    call("DELETE", route + "?version=1", 409)
    assert call("POST", "/tasks", 200, data) == first
    cleared = call("PUT", route, 200, {"title": "clear", "version": 2})
    assert cleared["note"] is None and cleared["version"] == 3
    call("DELETE", route + "?version=3", 204)
    call("DELETE", route + "?version=3", 404)
    assert call("POST", "/tasks", 200, data) == first
    call("GET", route, 404)
    print("CRUD, validation, null, UTF-8, cursor, replay after edit/delete passed", flush=True)


def concurrent(api, sql):
    payload = {"title": "并发", "request_id": "parallel", "note": ""}
    with contextlib.ExitStack() as stack:
        def issue(method, path, data):
            return stack.enter_context(contextlib.closing(api.send(method, path, data)))
        requests = [issue("POST", "/tasks", payload) for _ in range(6)]
        responses = [api.receive(conn) for conn in requests]
        assert sorted(s for s, _ in responses) == [200] * 5 + [201]
        task = responses[0][1]
        assert task["note"] == "" and all(t == task for _, t in responses)
        route = f"/tasks/{task['id']}"
        requests = [issue("PUT", route, {"version": 1, "title": label}) for label in ("A", "B")]
        responses = [api.receive(conn) for conn in requests]
        assert sorted(s for s, _ in responses) == [200, 409]
        winner = next(t for s, t in responses if s == 200)
        assert api.expect("GET", route, 200) == winner and winner["version"] == 2
    assert sql("SELECT count(*) FROM tasks_api.receipts WHERE request_id='parallel';") == "1"
    print("concurrent creation and optimistic write conflict passed", flush=True)


def faults(api, sql):
    # Fixture-only, isolated triggers. No diagnostic route or sleep in the app.
    sql("""
        CREATE FUNCTION tasks_api.inject() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            IF current_setting('tasks_api.test_dirty', true) = 'dirty' THEN
                RAISE EXCEPTION 'session not reset';
            END IF;
            IF NEW.title = 'rollback' THEN RAISE EXCEPTION 'private diagnostic'; END IF;
            IF NEW.title = 'late' THEN PERFORM pg_sleep(1.4); END IF;
            PERFORM set_config('tasks_api.test_dirty', 'dirty', false);
            RETURN NEW;
        END $$;
        CREATE TRIGGER private_fault BEFORE INSERT ON tasks_api.tasks
        FOR EACH ROW EXECUTE FUNCTION tasks_api.inject();
    """)
    failed = {"title": "rollback", "request_id": "same-key"}
    assert api.expect("POST", "/tasks", 503, failed) == {"error": "database_unavailable"}
    assert sql("SELECT count(*) FROM tasks_api.receipts WHERE request_id='same-key';") == "0"
    api.expect("POST", "/tasks", 201, dict(failed, title="fixed"))
    for i in range(5):
        api.expect("POST", "/tasks", 201, {"title": "clean", "request_id": f"clean-{i}"})
    late = {"title": "late", "request_id": "uncertain"}
    assert api.expect("POST", "/tasks", 503, late) == {"error": "execution_unknown"}
    # Local timeout cannot promise remote rollback. Observe the actual commit,
    # then issue a deliberate, same-key client retry.
    def committed():
        return sql("SELECT id FROM tasks_api.receipts WHERE request_id='uncertain';")
    late_id = int(until(committed, bool))
    saved = api.expect("POST", "/tasks", 200, late)
    assert saved["id"] == late_id
    assert sql("SELECT count(*) FROM tasks_api.tasks WHERE title='late';") == "1"
    print("atomic rollback, unknown result, late commit and deduplication passed", flush=True)


def queue(api, sql, psql, admin, root):
    def observe(active, queued):
        def reached(m):
            db = m["database"]
            return (db["pg_client_active_slots"] == active and db["pg_client_waiters"] == queued
                    and db["pending_operations"] == active + queued)
        return until(api.metrics, reached, 0.8)

    with contextlib.ExitStack() as stack:
        lock = sp.Popen(psql, stdin=sp.PIPE, stdout=sp.PIPE, text=True, env=admin, cwd=root)
        try:
            lock.stdin.write("BEGIN; LOCK tasks_api.tasks IN ACCESS EXCLUSIVE MODE;\n")
            lock.stdin.flush()
            until(lambda: sql("SELECT count(*) FROM pg_locks WHERE relation='tasks_api.tasks'::regclass "
                              "AND granted AND mode='AccessExclusiveLock';"), lambda n: n == "1")
            holders = [stack.enter_context(contextlib.closing(api.send("GET", "/tasks"))) for _ in range(4)]
            observe(4, 0)
            waiting = api.send("POST", "/tasks", {"title": "aborted", "request_id": "aborted"})
            with contextlib.closing(waiting):
                before = observe(4, 1)
                waiting.sock.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
            after = observe(4, 0)
            assert after["errors"]["counts"]["peer_reset"] > before["errors"]["counts"]["peer_reset"]
            assert after["database"]["pending_bytes"] < before["database"]["pending_bytes"]
            blocked = {"title": "expired", "request_id": "expired"}
            assert api.expect("POST", "/tasks", 503, blocked) == {"error": "database_unavailable"}
        finally:
            try:
                lock.communicate("ROLLBACK;\n", timeout=3)
            except sp.TimeoutExpired:
                lock.kill()
                lock.wait(timeout=3)
                raise
        for holder in holders:
            assert api.receive(holder)[0] == 200
    api.expect("GET", "/tasks", 200)
    assert sql("SELECT count(*) FROM tasks_api.receipts WHERE request_id IN ('aborted','expired');") == "0"
    print("queued HTTP reset, acquire expiry, no orphan writes and recovery passed", flush=True)


def verify(api, sql, service, root):
    metrics = api.metrics()["database"]
    for key in ("pg_client_waiters", "pg_client_active_slots", "pending_operations", "pending_bytes"):
        assert metrics[key] == 0, (key, metrics[key])
    assert metrics["pg_client_metrics_valid"] and metrics["pg_client_peak_active_slots"] == 4
    assert 1 <= metrics["pg_client_peak_waiters"] <= 8
    assert metrics["pg_client_acquire_timeouts"] >= 1 and metrics["unknown_results"] >= 1
    assert metrics["pg_client_discarded_connections"] >= 1
    sessions = "SELECT count(*) FROM pg_stat_activity WHERE usename='work'"
    assert 1 <= int(sql(sessions)) <= 4
    assert sql(sessions + " AND (state <> 'idle' OR query <> 'DISCARD ALL')") == "0"
    resets = (root / "postgres.log").read_text().count("execute <unnamed>: DISCARD ALL")
    assert resets > 0, "no DISCARD ALL observed by the private server"
    assert api.receive(api.send("POST", "/__ku/drain"), False)[0] == 403
    assert api.receive(api.send("POST", "/__ku/drain", control=True), False)[0] == 200
    assert service.wait(timeout=5) == 0
    until(lambda: sql(sessions), lambda n: n == "0")
    print("observed strict resets", resets, "pending bytes 0, sessions after drain 0", flush=True)


def run(args):
    if not __debug__:
        raise RuntimeError("acceptance requires Python assertions")
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="tasks-", dir=args.scratch) as temporary:
        root = Path(temporary).resolve()
        env = dict(PATH=os.environ["PATH"], HOME=str(root), TMPDIR=str(root),
                   LC_ALL="C", PGCLIENTENCODING="UTF8", KU_EVENT_LOOPS="1",
                   KU_BLOCKING_THREADS="4", KU_DB_MAX_CONNECTIONS="4",
                   KU_DB_MAX_WAITERS="8", KU_DB_MAX_PENDING_BYTES="1048576")
        bindir, binary = build(args, root, env)
        with cluster(root, env, bindir) as (sql, psql, admin):
            api = Api(port(), secrets.token_hex(24))
            (root / "http.addr").write_text(f"{HOST}:{api.number}")
            runtime = dict(env, KU_SERVICE_CONTROL_TOKEN=api.token)
            with owned([binary], root, runtime, "http.log") as service:
                def ready():
                    if service.poll() is not None:
                        details = (root / "http.log").read_text().replace(api.token, "<control>")
                        details = re.sub(r"[0-9a-f]{48}", "<redacted>", details)
                        raise RuntimeError(f"HTTP startup failed ({service.returncode}) {details[:512]}")
                    try:
                        return api.metrics()
                    except ConnectionRefusedError:
                        return None
                until(ready, bool)
                crud(api, sql)
                concurrent(api, sql)
                faults(api, sql)
                queue(api, sql, psql, admin, root)
                verify(api, sql, service, root)
    print("PASS (owned cluster, binary and credentials removed)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ku", required=True, type=Path)
    parser.add_argument("--pg-config", required=True, type=Path)
    parser.add_argument("--scratch", type=Path)
    opts = parser.parse_args()
    opts.ku = opts.ku.resolve(strict=True)
    opts.pg_config = opts.pg_config.absolute()
    run(opts)
