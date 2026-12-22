#!/usr/bin/env python3
"""Real HTTP -> PostgreSQL acceptance in a private disposable cluster.

No existing db.conn, credentials or database are read. Requires PostgreSQL server
tools and libpq development files. Proxy faults affect only this fixture. Output
is evidence, never a claim that an unknown write was rolled back. By default the
synchronous and named async handlers run sequentially in separate private
clusters. The requested output embeds both independent lane reports, including
the current phase, so the existing CI artifact retains either lane's failure.
"""

import argparse
import concurrent.futures
from contextlib import closing, contextmanager
from enum import Enum
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import select
import shutil
import signal
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import threading
import time
import traceback

sys.dont_write_bytecode = True
from multiloop_load import process_sample

TASK_EXAMPLE_BACKENDS = ("native", "runner", "run")
TASK_EXAMPLE_LANES = tuple(f"tasks-{backend}" for backend in TASK_EXAMPLE_BACKENDS)


def deadline_remaining(deadline):
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError("HTTP absolute recovery deadline exceeded")
    return remaining


class DeadlineSocket(socket.socket):
    """One absolute budget, including every buffered HTTP receive and send."""

    def __init__(self, deadline):
        self.deadline = deadline
        super().__init__(socket.AF_INET, socket.SOCK_STREAM)

    def connect(self, address):
        self.settimeout(deadline_remaining(self.deadline))
        return super().connect(address)

    def sendall(self, data, flags=0):
        remaining = memoryview(data)
        while remaining:
            self.settimeout(deadline_remaining(self.deadline))
            sent = super().send(remaining, flags)
            if not sent:
                raise ConnectionError("HTTP request write made no progress")
            remaining = remaining[sent:]

    def recv_into(self, buffer, nbytes=0, flags=0):
        # socket.makefile -> SocketIO -> recv_into is the path used by
        # http.client's buffered status/header/body readers. A socket timeout
        # set only at connection creation would renew on every such read.
        self.settimeout(deadline_remaining(self.deadline))
        return super().recv_into(buffer, nbytes, flags)


class DeadlineHTTPConnection(http.client.HTTPConnection):
    """Private literal-IPv4 fixture connection; no DNS, tunnel or retry path."""

    def __init__(self, host, port, deadline):
        if host != "127.0.0.1":
            raise ValueError("absolute-deadline fixture requires literal loopback IPv4")
        super().__init__(host, port)
        self.deadline = deadline

    def connect(self):
        deadline_remaining(self.deadline)  # Do not even open a socket after expiry.
        connection = DeadlineSocket(self.deadline)
        try:
            connection.connect((self.host, self.port))
            connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        except BaseException:
            connection.close()
            raise
        self.sock = connection


def recover_new_reads(request, observe, expected, recovery, *, began, deadline_seconds,
                      max_new_reads, intermediate_errors, start_event, progress):
    """Observe bounded fresh reads after a fault; never replay the failed operation."""
    deadline = began + deadline_seconds
    recovery.update(observations=[], recovered=False, failed_request_replay=False,
                    started_monotonic=began, absolute_deadline_monotonic=deadline,
                    start_event=start_event,
                    max_new_reads=max_new_reads,
                    probe_schedule="earliest start at began + index * window / max_new_reads; overdue probes start immediately",
                    stop_reason="request_or_validation_error",
                    deadline_semantics=f"one absolute {deadline_seconds:g}s window; each new request has min(4s, remaining window), including connect/write/all reads")
    allowed = {"error:" + code for code in intermediate_errors}
    try:
        for index in range(max_new_reads):
            now = time.monotonic()
            if now >= deadline:
                break
            # Spread the bounded fresh reads over the existing window. Eight
            # fast acquire errors must not consume every probe in its first
            # second. Waiting does not renew either absolute deadline.
            scheduled = began + index * deadline_seconds / max_new_reads
            if now < scheduled:
                time.sleep(min(scheduled - now, deadline - now))
            if time.monotonic() >= deadline:
                break
            progress(index + 1)
            # Progress checkpoints and scheduling consume the same window too.
            if time.monotonic() >= deadline:
                break
            try:
                body = request("/read", deadline=deadline)
            finally:
                observation = dict(observe())
                observation["recovery_scheduled_monotonic"] = scheduled
                observation["recovery_elapsed_seconds"] = time.monotonic() - began
                recovery["observations"].append(observation)
            if body.startswith("error:"):
                assert body in allowed, observation
                continue
            assert json.loads(body) == expected, observation
            deadline_remaining(deadline)
            recovery["recovered"] = True
            recovery["stop_reason"] = "recovered"
            break
        if not recovery["recovered"]:
            recovery["stop_reason"] = ("absolute_deadline" if time.monotonic() >= deadline
                                       else "new_read_limit")
    finally:
        recovery["finished_monotonic"] = time.monotonic()
        recovery["elapsed_seconds"] = recovery["finished_monotonic"] - began
        recovery["full_deadline_window_elapsed"] = recovery["finished_monotonic"] >= deadline
        if recovery["full_deadline_window_elapsed"] and not recovery["recovered"]:
            recovery["stop_reason"] = "absolute_deadline"
    if recovery["finished_monotonic"] > deadline or (
            not recovery["recovered"] and recovery["finished_monotonic"] >= deadline):
        recovery["recovered"] = False
        recovery["stop_reason"] = "absolute_deadline"
        raise TimeoutError(f"database recovery absolute deadline exceeded after {len(recovery['observations'])} new read requests")
    assert recovery["recovered"], recovery


def recover_fault_reads(request, report, expected, recovery_key, source_request, *,
                        start_event, progress):
    """Use the fault response's completion, including later checkpoint/oracle time."""
    recovery = {}
    report[recovery_key] = recovery
    recover_new_reads(request, lambda: report["last_request"], expected, recovery,
                      began=source_request["finished_monotonic"],
                      deadline_seconds=report["parameters"]["fault_recovery_deadline_seconds"],
                      max_new_reads=report["parameters"]["disconnect_recovery_max_new_reads"],
                      intermediate_errors=report["parameters"]["disconnect_recovery_intermediate_errors"],
                      start_event=start_event, progress=progress)


SESSION_OBSERVATION_SQL = (
    "WITH sessions AS MATERIALIZED ("
    "SELECT pid, state, query_start, state_change, wait_event_type, wait_event, "
    "left(query, 128) AS query_prefix FROM pg_stat_activity "
    "WHERE application_name='ku_runtime_acceptance') "
    "SELECT json_build_object('count', (SELECT count(*) FROM sessions), "
    "'rows', (SELECT COALESCE(json_agg(observed), '[]'::json) FROM "
    "(SELECT * FROM sessions ORDER BY pid LIMIT 24) AS observed))")


def observe_database_connections(sql, history, *, maximum, began, deadline,
                                 max_observations=8, progress=None):
    """Observe remote session retirement; never replay a business operation.

    Client lease destruction does not synchronously terminate its server query.
    Every observation includes a total count and at most 24 state rows from the
    same read-only statement. The caller supplies the already running window.
    """
    if not 1 <= max_observations <= 8 or maximum < 0:
        raise ValueError("invalid bounded database connection observation")
    if deadline is None and max_observations != 1:
        raise ValueError("immediate observation cannot introduce a wait")
    history.update(observations=[], recovered=False, started_monotonic=began,
                   absolute_deadline_monotonic=deadline, maximum_connections=maximum,
                   max_observations=max_observations, row_limit=24,
                   query_prefix_characters=128, business_operation_replay=False,
                   probe_schedule="first observation immediately; later earliest starts at began + index * original_window / max_observations; overdue slots do not renew the window",
                   stop_reason="observation_error")

    def remaining():
        value = deadline - time.monotonic()
        if value <= 0:
            raise TimeoutError("database session retirement absolute deadline exceeded")
        return value

    try:
        for index in range(max_observations):
            scheduled = began if deadline is None else began + index * (deadline - began) / max_observations
            if deadline is not None:
                remaining()
                wait = scheduled - time.monotonic()
                if index and wait > 0:
                    time.sleep(min(wait, remaining()))
                remaining()
            if progress is not None:
                progress(index + 1)
            if deadline is not None:
                remaining()  # Checkpoints cannot renew the original window.
            observation = {"sequence": index + 1, "scheduled_monotonic": scheduled,
                           "started_monotonic": time.monotonic()}
            history["observations"].append(observation)
            try:
                value = json.loads(sql(SESSION_OBSERVATION_SQL, deadline=deadline))
                if (not isinstance(value, dict) or type(value.get("count")) is not int
                        or value["count"] < 0 or not isinstance(value.get("rows"), list)
                        or len(value["rows"]) > 24
                        or any(not isinstance(row, dict) for row in value["rows"])):
                    raise ValueError("invalid bounded database session observation")
                observation.update(count=value["count"], rows=value["rows"])
            except Exception as error:
                observation["error"] = f"{type(error).__name__}: {error}"[:1024]
                raise
            finally:
                observation["finished_monotonic"] = time.monotonic()
            if deadline is not None:
                remaining()  # A late zero/count below the cap is not a pass.
            if value["count"] <= maximum:
                history.update(recovered=True, stop_reason="observed_within_limit")
                return value["count"]
        history["stop_reason"] = "observation_limit"
        raise AssertionError(f"database connections remain above {maximum}: {value['count']}")
    except TimeoutError:
        history["stop_reason"] = "absolute_deadline"
        raise
    finally:
        history["finished_monotonic"] = time.monotonic()
        history["elapsed_seconds"] = history["finished_monotonic"] - began


def wait_service_exit(service, deadline):
    """The HTTP drain and direct process wait consume one existing window."""
    try:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("service drain absolute deadline exceeded")
        service.wait(timeout=remaining)
        if time.monotonic() >= deadline:
            raise TimeoutError("service drain absolute deadline exceeded")
    except (subprocess.TimeoutExpired, TimeoutError):
        if service.poll() is None:
            service.kill()
            service.wait(timeout=3)
        raise TimeoutError("service did not terminate within the shared 5 second drain window")


def port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def checkpoint(report, output, phase, **details):
    """Keep one atomic current checkpoint, including during fixture cleanup."""
    report["current_phase"] = phase
    report["phase_details"] = details
    report["updated_monotonic"] = time.monotonic()
    output = Path(output)
    output.parent.mkdir(parents=True, exist_ok=True)
    pending = output.with_name(output.name + ".tmp")
    pending.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    pending.replace(output)
    print(json.dumps({"phase": phase, **details}, ensure_ascii=False), flush=True)


class ToolTreeCleanup(Enum):
    UNCONFIRMED = "unconfirmed"


def run(args, progress=None, timeout_seconds=60, deadline=None, observe_child=None, **kwargs):
    """Wait for the tool, not EOF from an intentionally backgrounded server.

    Windows subprocess.run kills only its direct child on timeout, then calls
    communicate without a deadline. A descendant retaining stdout can therefore
    outlive that timeout. Files avoid pipe-reader joins; the outer acceptance
    process owns containment of the complete private fixture process tree.
    """
    tool = Path(str(args[0])).name
    operation = next((str(arg) for arg in args[1:] if str(arg) in ("start", "stop")), None)
    label = tool + (":" + operation if operation else "")
    if timeout_seconds <= 0 or timeout_seconds > 60:
        raise ValueError("fixture tool timeout must be positive and at most 60 seconds")
    if deadline is None and timeout_seconds != 60:
        deadline = time.monotonic() + timeout_seconds

    def wait_budget():
        if deadline is None:
            return timeout_seconds
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError(f"{tool} absolute acceptance deadline exceeded")
        return min(timeout_seconds, remaining)

    def mark(state, **details):
        phase = label + ":" + state
        if progress:
            progress(phase, **details)
        else:
            print(json.dumps({"phase": phase, **details}), flush=True)

    wait_budget()  # Do not launch another tool after an expired window.
    mark("starting", timeout_seconds=timeout_seconds)
    began = time.monotonic()
    tool_tree_unconfirmed = False
    try:
        with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
            child = None
            launch_attempted = False
            timed_out = False
            cleanup_error = None
            try:
                wait_budget()  # Checkpoints, file setup and Popen consume the window.
                launch_attempted = True
                child = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr, **kwargs)
                mark("running", pid=child.pid, timeout_seconds=timeout_seconds)
                try:
                    if observe_child is not None:
                        observe_child(child, time.monotonic() + wait_budget())
                    child.wait(timeout=wait_budget())
                    wait_budget()  # Process creation and a late exit count too.
                except (subprocess.TimeoutExpired, TimeoutError):
                    timed_out = True
            except BaseException as error:
                # Preserve the original exception, including interruptions. A
                # directly reaped launcher cannot certify its descendants.
                tool_tree_unconfirmed = (
                    child is not None
                    or (launch_attempted and not isinstance(error, Exception)))
                raise
            finally:
                if child is not None:
                    try:
                        must_stop = timed_out or child.poll() is None
                    except BaseException:
                        tool_tree_unconfirmed = True
                        raise
                    if must_stop:
                        tool_tree_unconfirmed = True
                        try:
                            child.kill()
                            child.wait(timeout=5)
                        except (OSError, subprocess.TimeoutExpired) as error:
                            cleanup_error = f"{type(error).__name__}: {error}"
            captured = []
            sizes = []
            for stream in (stdout, stderr):
                sizes.append(stream.seek(0, os.SEEK_END))
                stream.seek(max(0, sizes[-1] - 65536))
                captured.append(stream.read(65536).decode("utf-8", errors="replace"))
            out, err = captured
            mark("timeout" if timed_out else "finished", pid=child.pid, exit_code=child.returncode,
                 elapsed_seconds=time.monotonic() - began, stdout_bytes=sizes[0], stderr_bytes=sizes[1],
                 stdout_tail=out[-2000:], stderr_tail=err[-4000:], direct_child_cleanup_error=cleanup_error)
            if deadline is not None and time.monotonic() >= deadline:
                timed_out = True  # Output capture and its checkpoint share the cap.
            if timed_out:
                tool_tree_unconfirmed = True
                message = f"{tool} exceeded {timeout_seconds:g} seconds; direct-child cleanup: {cleanup_error or 'reaped'}"
                if deadline is not None:
                    raise TimeoutError(message)
                raise RuntimeError(message)
            if tool_tree_unconfirmed:
                raise RuntimeError(f"{tool} required forced termination; direct-child cleanup: {cleanup_error or 'reaped'}")
            if any(size > 65536 for size in sizes):
                raise RuntimeError(f"{tool} exceeded the fixture's 65536-byte per-stream output limit")
            if child.returncode:
                raise RuntimeError(f"{tool} failed: {err[-4000:]}")
            return out.strip()
    except BaseException as error:
        if tool_tree_unconfirmed:
            error.fixture_tool_tree_cleanup = ToolTreeCleanup.UNCONFIRMED
        raise


def cleanup_fixture(report, output, service, proxy, data, stop_database, started,
                    on_checkpoint=None):
    """Attempt every cleanup and save its result even if another cleanup fails."""
    errors = []

    def mark(phase, **details):
        checkpoint(report, output, phase, **details)
        if on_checkpoint is not None:
            on_checkpoint(report)

    def clean(label, action):
        mark("cleanup:" + label + ":starting")
        try:
            action()
        except Exception as error:
            errors.append({"stage": label, "error": f"{type(error).__name__}: {error}"})

    def stop_service():
        if service is not None and service.poll() is None:
            service.kill()
            service.wait(timeout=5)

    try:
        clean("http", stop_service)
        if proxy is not None:
            clean("proxy", proxy.close)
        # pg_ctl may have created a server before its launching tool failed.
        # Only this fixture's private data path is inspected or stopped.
        if stop_database is not None and (started or (Path(data) / "postmaster.pid").is_file()):
            clean("postgres", stop_database)
    finally:
        report["cleanup_errors"] = errors
        if errors:
            report["status"] = "failed"
        mark("cleanup:finished", error_count=len(errors))
    if errors:
        raise RuntimeError(f"private PostgreSQL fixture cleanup failed: {errors}")


def prepare_windows_pg_directory(root, report):
    """Give only this user's restricted PostgreSQL token the fixture's access.

    PostgreSQL 17 reexecutes initdb with Administrators and Power Users marked
    deny-only (src/common/restricted_token.c). Python's Windows mkdir(0700)
    grants SYSTEM, Administrators and OWNER RIGHTS; the owner can itself be
    Administrators. Add the actual user SID on this newly created private root,
    keeping the protected ACL and all parent directories unchanged. Do not set
    PG_RESTRICT_EXEC, which would bypass PostgreSQL's normal token transition.
    """
    if sys.platform != "win32":
        return
    root = Path(root)
    if (root.is_symlink() or not root.is_dir()
            or not root.name.startswith("ku-http-pg-acceptance-")
            or root.resolve().parent != Path(tempfile.gettempdir()).resolve()):
        raise ValueError("PostgreSQL ACL setup requires this fixture's private temporary root")
    script = r"""
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$root = $env:KU_PG_FIXTURE_ROOT
$sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User
$evidence = @{user_sid=$sid.Value; engine_version=$PSVersionTable.PSVersion.ToString();
  engine_edition=$PSVersionTable.PSEdition; engine_home=$PSHOME; module_path=$env:PSModulePath;
  rights='Modify'; inheritance='ContainerInherit,ObjectInherit';
  scope='private fixture root and inherited children only'}
try {
    $before = Get-Acl -LiteralPath $root
    $evidence.sddl_before = $before.Sddl
    $evidence.owner_before = $before.Owner
    $parent = [System.IO.Directory]::GetParent($root).FullName
    $evidence.parent_sddl_before = (Get-Acl -LiteralPath $parent).Sddl
    $requiredRights = [System.Security.AccessControl.FileSystemRights]::Modify
    $requiredInheritance = [System.Security.AccessControl.InheritanceFlags]'ContainerInherit, ObjectInherit'
    $rule = [System.Security.AccessControl.FileSystemAccessRule]::new(
        $sid, $requiredRights, $requiredInheritance,
        [System.Security.AccessControl.PropagationFlags]::None,
        [System.Security.AccessControl.AccessControlType]::Allow)
    $before.AddAccessRule($rule)
    Set-Acl -LiteralPath $root -AclObject $before
    $after = Get-Acl -LiteralPath $root
    $evidence.owner_after = $after.Owner
    $evidence.sddl_after = $after.Sddl
    $evidence.parent_sddl_after = (Get-Acl -LiteralPath $parent).Sddl
    $matchingRules = @()
    foreach ($entry in $after.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier])) {
        $entrySid = $entry.IdentityReference.Translate([System.Security.Principal.SecurityIdentifier]).Value
        if ($entrySid -eq $sid.Value) {
            $matchingRules += @{sid=$entrySid;
              allow=($entry.AccessControlType -eq [System.Security.AccessControl.AccessControlType]::Allow);
              modify=(($entry.FileSystemRights -band $requiredRights) -eq $requiredRights);
              object_and_container_inherit=(($entry.InheritanceFlags -band $requiredInheritance) -eq $requiredInheritance);
              applies_to_root=($entry.PropagationFlags -eq [System.Security.AccessControl.PropagationFlags]::None)}
        }
    }
    $evidence.current_user_access_rules = $matchingRules
    $evidence.current_user_modify_inheritable = @($matchingRules | Where-Object {
        $_.allow -and $_.modify -and $_.object_and_container_inherit -and $_.applies_to_root
    }).Count -gt 0
} catch {
    $evidence.error = $_.Exception.Message
    $evidence | ConvertTo-Json -Compress
    exit 1
}
$evidence | ConvertTo-Json -Compress -Depth 4
"""
    # A pwsh parent exports its Core-only module search path. Windows PowerShell
    # must build its own defaults to load Microsoft.PowerShell.Security/Get-Acl.
    # Change only this child's copy; PATH/libpq and the caller stay untouched.
    environment = {name: value for name, value in os.environ.items() if name.upper() != "PSMODULEPATH"}
    environment["KU_PG_FIXTURE_ROOT"] = str(root.resolve())
    result = subprocess.run(["powershell.exe", "-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script],
                            capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=20,
                            env=environment)
    evidence = {"exit_code": result.returncode, "python_version": sys.version,
                "child_psmodulepath_removed": True,
                "parent_psmodulepath_present": any(name.upper() == "PSMODULEPATH" for name in os.environ),
                "stdout_tail": result.stdout[-12000:], "stderr_tail": result.stderr[-2000:]}
    report["windows_pg_directory_acl"] = evidence
    if result.returncode or len(result.stdout) > 12000:
        raise RuntimeError(f"private PostgreSQL directory ACL setup failed: {evidence}")
    evidence["acl"] = json.loads(result.stdout)
    del evidence["stdout_tail"]
    if evidence["acl"]["parent_sddl_before"] != evidence["acl"]["parent_sddl_after"]:
        raise RuntimeError("PostgreSQL fixture parent ACL changed during private root setup")
    if evidence["acl"].get("current_user_modify_inheritable") is not True:
        raise RuntimeError("PostgreSQL fixture user SID lacks the required inherited Modify rule")


class PoolWaitWireProbe:
    """Observe complete client Parse/Query frames in the private plaintext lane."""

    LABELS = {b"/* ku_pool_h */": "H", b"/* ku_pool_w */": "W", b"/* ku_pool_n */": "N"}

    def __init__(self):
        self.lock = threading.Lock()
        self.queries = []
        self.errors = []

    def snapshot(self):
        with self.lock:
            if self.errors:
                raise AssertionError(f"pool-wait wire observation failed: {self.errors[0]}")
            return list(self.queries)

    def fail(self, error):
        with self.lock:
            if not self.errors:
                self.errors.append(str(error))

    def frontend(self):
        pending = bytearray()
        startup = True

        def feed(data):
            nonlocal startup
            if not data:
                if startup or pending:
                    self.fail("incomplete frontend frame")
                return
            pending.extend(data)
            while len(pending) >= (4 if startup else 5):
                offset = 0 if startup else 1
                length = int.from_bytes(pending[offset:offset + 4], "big")
                if not (8 if startup else 4) <= length <= 2 * 1024 * 1024:
                    raise ValueError("bounded frontend protocol frame has invalid length")
                if len(pending) < offset + length:
                    return
                frame = bytes(pending[:offset + length])
                del pending[:offset + length]
                if startup:
                    if int.from_bytes(frame[4:8], "big") != 196608:
                        raise ValueError("expected PostgreSQL 3.0 plaintext startup")
                    startup = False
                elif frame[0] in (ord("P"), ord("Q")):
                    query = frame[5:]
                    if frame[0] == ord("P"):
                        _, separator, query = query.partition(b"\0")
                        if not separator:
                            raise ValueError("invalid Parse frame")
                    query, separator, _ = query.partition(b"\0")
                    if not separator:
                        raise ValueError("unterminated query in frontend frame")
                    label = next((label for marker, label in self.LABELS.items()
                                  if query.endswith(marker)), None)
                    label = label or ("reset" if query == b"DISCARD ALL" else "other")
                    with self.lock:
                        if len(self.queries) == 16:
                            raise ValueError("pool-wait query evidence exceeds bound")
                        self.queries.append({"label": label, "message": chr(frame[0])})

        return feed


class DatabaseProxy:
    """Bounded test proxy; lose one confirmed INSERT acknowledgement."""

    def __init__(self, backend, frontend_probe=None):
        self.backend = backend
        self.frontend_probe = frontend_probe
        self.listener = socket.socket()
        self.listener.bind(("127.0.0.1", 0))
        self.listener.listen(8)
        self.listener.settimeout(0.1)
        self.port = self.listener.getsockname()[1]
        self.stopping = threading.Event()
        self.drop_insert = threading.Event()
        self.dropped = threading.Event()
        self.workers = []
        self.sockets = []
        self.lock = threading.Lock()
        self.capacity = threading.BoundedSemaphore(8)
        self.thread = threading.Thread(target=self.accept, daemon=True)
        self.thread.start()

    def accept(self):
        while not self.stopping.is_set():
            try:
                client, _ = self.listener.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            if not self.capacity.acquire(blocking=False):
                client.close()
                continue
            worker = threading.Thread(target=self.forward, args=(client,), daemon=True)
            self.workers.append(worker)
            worker.start()

    def forward_response(self, client, pending, data):
        # Forward complete messages from this recv together. One socket write
        # per DataRow can consume a short query budget in the test proxy alone.
        pending.extend(data)
        offset = 0
        while len(pending) - offset >= 5:
            length = struct.unpack_from("!I", pending, offset + 1)[0]
            if not 4 <= length <= 2 * 1024 * 1024:
                raise RuntimeError("fixture protocol frame exceeds bound")
            end = offset + 1 + length
            if len(pending) < end:
                break
            if (pending[offset] == ord("C") and pending.startswith(b"INSERT ", offset + 5, end)
                    and self.drop_insert.is_set()):
                if offset:
                    client.sendall(pending[:offset])
                self.drop_insert.clear()
                self.dropped.set()
                return False
            offset = end
        if offset:
            client.sendall(pending[:offset])
            del pending[:offset]
        return True

    def forward(self, client):
        backend = None
        observe_frontend = self.frontend_probe.frontend() if self.frontend_probe else None
        try:
            backend = socket.create_connection(("127.0.0.1", self.backend), timeout=2)
            with self.lock:
                self.sockets.extend([client, backend])
            pending = bytearray()
            while not self.stopping.is_set():
                readable, _, _ = select.select([client, backend], [], [], 0.1)
                for source in readable:
                    data = source.recv(65536)
                    if source is client and observe_frontend:
                        observe_frontend(data)
                    if not data:
                        return
                    if source is client:
                        backend.sendall(data)
                        continue
                    if not self.forward_response(client, pending, data):
                        return
        except ValueError as error:
            if self.frontend_probe:
                self.frontend_probe.fail(error)
        except OSError:
            pass
        finally:
            for connection in (client, backend):
                if connection is not None:
                    with self.lock:
                        if connection in self.sockets:
                            self.sockets.remove(connection)
                    connection.close()
            self.capacity.release()

    def close(self):
        self.stopping.set()
        self.listener.close()
        self.thread.join(timeout=3)
        with self.lock:
            for connection in self.sockets:
                try:
                    connection.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
        for worker in self.workers:
            worker.join(timeout=3)
        if self.thread.is_alive() or any(worker.is_alive() for worker in self.workers):
            raise RuntimeError("fixture proxy failed to terminate")


def parse_args(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ku", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--loops", type=int, default=4)
    parser.add_argument("--performance-seconds", type=int, default=0, help="Run only bounded read throughput for 3..60s; omit fault replay")
    parser.add_argument("--profile", choices=["debug", "release"], default="debug")
    parser.add_argument("--lane", choices=["both", "sync", "async", "tasks", "typed", "async-example", "pool-wait", *TASK_EXAMPLE_LANES], default="both",
                        help="Run independent sync and/or named async HTTP -> PostgreSQL lifecycles")
    parser.add_argument("--database-owner-config", type=Path,
                        help="Private installed-archive verifier only; parent retains the direct postgres child")
    parser.add_argument("--installed-contracts", action="store_true",
                        help="Additional private installed-SDK ordinary/typed/reset/owned checks; never performance scoring")
    parser.add_argument("--tasks-example", action="store_true",
                        help="Run only the HTTP + PG task-list example from the installed Ku")
    parser.add_argument("--tasks-async", action="store_true",
                        help="Use the named async task-list example and verify request IDs")
    parser.add_argument("--tasks-backend", choices=[*TASK_EXAMPLE_BACKENDS, "all"],
                        help="Use native, explicit Runner, direct ku run, or independently test all three")
    parser.add_argument("--typed-example", action="store_true",
                        help="Check a synchronous typed PG query with native, ku run, and explicit Runner")
    parser.add_argument("--async-example", action="store_true",
                        help="Check asynchronous PG wait, cancellation and recovery with all three entry points")
    parser.add_argument("--pool-wait-example", action="store_true",
                        help="Check native cancellation and expiry of a PostgreSQL pool waiter before send")
    args = parser.parse_args(argv)
    if args.performance_seconds and not 3 <= args.performance_seconds <= 60:
        parser.error("performance-seconds must be 3..60")
    if args.performance_seconds and args.installed_contracts:
        parser.error("installed contracts cannot change a performance workload")
    if args.tasks_async and not args.tasks_example:
        parser.error("--tasks-async requires --tasks-example")
    if args.tasks_backend == "all" and not args.tasks_async:
        parser.error("--tasks-backend all requires --tasks-async")
    if args.tasks_example or args.typed_example or args.async_example or args.pool_wait_example:
        if args.performance_seconds or args.installed_contracts:
            parser.error("the installed examples are standalone functional verification")
        args.profile = "release"
        task_lanes = list(TASK_EXAMPLE_LANES) if args.tasks_backend == "all" else ["tasks"] * args.tasks_example
        lanes = (task_lanes + ["typed"] * args.typed_example
                 + ["async-example"] * args.async_example + ["pool-wait"] * args.pool_wait_example)
        if args.lane not in [*lanes, "both"]:
            parser.error("requested lane does not match the selected examples")
        args.lanes = lanes if args.lane == "both" else [args.lane]
    elif args.lane in ("tasks", "typed", "async-example", "pool-wait", *TASK_EXAMPLE_LANES):
        parser.error("example lanes require their corresponding example flag")
    if args.tasks_example:
        args.tasks_backend = args.tasks_backend or "native"
    elif args.tasks_backend is not None:
        parser.error("--tasks-backend requires --tasks-example")
    return args


def windows_loaded_libpq(process, environment, deadline):
    """Read the actual child module path and PE machine while the test query runs."""
    import ctypes
    from ctypes import wintypes

    class ModuleEntry(ctypes.Structure):
        _fields_ = [("dwSize", wintypes.DWORD), ("th32ModuleID", wintypes.DWORD),
                    ("th32ProcessID", wintypes.DWORD), ("GlblcntUsage", wintypes.DWORD),
                    ("ProccntUsage", wintypes.DWORD), ("modBaseAddr", ctypes.c_void_p),
                    ("modBaseSize", wintypes.DWORD), ("hModule", wintypes.HMODULE),
                    ("szModule", wintypes.WCHAR * 256), ("szExePath", wintypes.WCHAR * 260)]

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.CreateToolhelp32Snapshot.argtypes = (wintypes.DWORD, wintypes.DWORD)
    kernel.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
    kernel.CloseHandle.argtypes = (wintypes.HANDLE,)
    kernel.CloseHandle.restype = wintypes.BOOL
    for method in (kernel.Module32FirstW, kernel.Module32NextW):
        method.argtypes = (wintypes.HANDLE, ctypes.POINTER(ModuleEntry))
        method.restype = wintypes.BOOL
    expected = Path(environment["KU_PG_RUNTIME_DIR"]) / "libpq.dll"
    invalid_handle = ctypes.c_void_p(-1).value
    while process.poll() is None and time.monotonic() < deadline:
        modules = kernel.CreateToolhelp32Snapshot(0x00000008, process.pid)  # TH32CS_SNAPMODULE
        if modules not in (None, invalid_handle):
            try:
                entry = ModuleEntry()
                entry.dwSize = ctypes.sizeof(entry)
                found = kernel.Module32FirstW(modules, ctypes.byref(entry))
                while found:
                    if entry.szModule.casefold() == "libpq.dll":
                        path = Path(entry.szExePath).resolve(strict=True)
                        if not path.samefile(expected):
                            raise ValueError("loaded libpq.dll differs from the selected provider")
                        with path.open("rb") as module:
                            dos = module.read(64)
                            if len(dos) != 64 or dos[:2] != b"MZ":
                                raise ValueError("loaded libpq.dll lacks a DOS header")
                            offset = struct.unpack_from("<I", dos, 60)[0]
                            if not 64 <= offset <= 1024 * 1024:
                                raise ValueError("loaded libpq.dll PE header offset is invalid")
                            module.seek(offset)
                            pe = module.read(26)
                        if (len(pe) != 26 or pe[:4] != b"PE\x00\x00"
                                or struct.unpack_from("<H", pe, 4)[0] != 0x8664
                                or struct.unpack_from("<H", pe, 24)[0] != 0x20b):
                            raise ValueError("loaded libpq.dll is not an AMD64 PE32+ DLL")
                        return {"path": str(path), "machine": "AMD64", "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}
                    found = kernel.Module32NextW(modules, ctypes.byref(entry))
            finally:
                kernel.CloseHandle(modules)
        time.sleep(min(0.015, max(0, deadline - time.monotonic())))
    return None


def windows_pg_runtime_environment(environment, report):
    """Only a verified private GNU DLL closure may replace the service PATH."""
    selected = environment.get('KU_PG_PRIVATE_MANIFEST')
    if not selected:
        return dict(environment)
    if sys.platform != 'win32':
        raise ValueError('private GNU libpq runtime manifest requires Windows')
    manifest_path = Path(selected)
    root = Path(environment['KU_PG_LIB']).resolve(strict=True)
    runtime = root / 'runtime'
    if (manifest_path.is_symlink() or manifest_path.resolve(strict=True) != root / 'manifest.json'
            or Path(environment['KU_PG_RUNTIME_DIR']).resolve(strict=True) != runtime
            or manifest_path.stat().st_size > 1024 * 1024):
        raise ValueError('private GNU libpq runtime paths differ from their owned root')
    manifest = json.loads(manifest_path.read_text(encoding='utf-8'))
    if (manifest.get('format') != 'ku-private-windows-gnu-pg-v1'
            or manifest.get('target') != 'x86_64-pc-windows-gnu'
            or manifest.get('tool_work_removed') is not True
            or not re.fullmatch(r'libpq-opaque-abi-ok:[1-9][0-9]*:8:8:4', manifest.get('opaque_abi', ''))):
        raise ValueError('private GNU libpq target/ABI preparation was not confirmed')
    inventory, import_library = manifest.get('dlls', []), manifest.get('import_library')
    if not isinstance(inventory, list) or not 1 <= len(inventory) <= 32 or not isinstance(import_library, dict):
        raise ValueError('private GNU DLL inventory exceeds its bound')
    names = set()
    for row, is_library in [(row, False) for row in inventory] + [(import_library, True)]:
        if not isinstance(row, dict):
            raise ValueError('private GNU inventory entry is not an object')
        name, size, expected = row.get('name', ''), row.get('size'), row.get('sha256', '')
        valid_name = name == 'libpq.dll.a' if is_library else bool(re.fullmatch(r'[A-Za-z0-9_+.-]+\.dll', name, re.I))
        if not valid_name:
            raise ValueError('private GNU library inventory has a non-plain filename')
        path = (root if is_library else runtime) / name
        if (path.is_symlink() or not path.is_file() or type(size) is not int or not 0 < size <= 64 * 1024 * 1024
                or path.stat().st_size != size or not re.fullmatch(r'[0-9a-f]{64}', expected)
                or hashlib.sha256(path.read_bytes()).hexdigest() != expected):
            raise ValueError('private GNU libpq file identity changed before execution')
        if not is_library:
            if name.casefold() in names:
                raise ValueError('private GNU DLL names collide')
            names.add(name.casefold())
    if ('libpq.dll' not in names or {entry.name.casefold() for entry in runtime.iterdir()} != names
            or manifest['import_library'].get('provider_sha256') != next(row['sha256'] for row in inventory if row['name'].casefold() == 'libpq.dll')):
        raise ValueError('private GNU import library and DLL inventory differ')
    expected_defaults = {'PGPASSFILE': 'empty-pgpass.conf', 'PGSERVICEFILE': 'empty-pg-service.conf',
                         'PGSYSCONFDIR': 'empty-pg-config'}
    if (manifest.get('connection_defaults') != expected_defaults
            or Path(manifest.get('loaded_libpq', '')).resolve() != runtime / 'libpq.dll'):
        raise ValueError('GNU libpq ABI probe did not identify its private provider/defaults')
    for key, name in expected_defaults.items():
        path = root / name
        valid = (path.is_dir() and not any(path.iterdir()) if key == 'PGSYSCONFDIR'
                 else path.is_file() and path.stat().st_size == 0)
        if path.is_symlink() or not valid:
            raise ValueError('private empty libpq connection-default input changed')
    system = next((value for key, value in environment.items() if key.upper() == 'SYSTEMROOT'), None)
    if not system:
        raise ValueError('private GNU runtime requires Windows SystemRoot')
    paths = [str(runtime), str(Path(system) / 'System32'), str(Path(system))]
    report['private_gnu_libpq'] = {'target': manifest['target'], 'provider': manifest['provider'],
        'import_library': manifest['import_library'], 'dlls': inventory,
        'runtime_path': paths, 'opaque_abi': manifest['opaque_abi'], 'wide_toolchain_path_in_service': False,
        'private_empty_connection_defaults': True}
    result = {key: value for key, value in environment.items() if not key.upper().startswith('PG')}
    result.update(PATH=os.pathsep.join(paths), PGCLIENTENCODING='UTF8')
    result.update({key: str(root / name) for key, name in expected_defaults.items()})
    return result


def installed_database_owner(args, lane, tools):
    """Only the direct parent verifier's new POSIX cluster, never a db.conn."""
    configured = getattr(args, "database_owner_config", None)
    if configured is None:
        return None
    if os.name == "nt" or configured.is_symlink():
        raise ValueError("external private database owner is POSIX-only")
    root = configured.parent.resolve()
    info = root.stat()
    if (info.st_uid != os.getuid() or stat.S_IMODE(info.st_mode) != 0o700
            or configured.name != "owner.json"):
        raise ValueError("private database owner directory differs")
    if configured.absolute() != configured.resolve():
        raise ValueError("private database owner record must not traverse links")
    with configured.open("rb") as incoming:
        raw = incoming.read(4097)
    if len(raw) > 4096:
        raise ValueError("private database owner record exceeds limit")
    spec = json.loads(raw)
    required = {"format", "lane", "root", "data", "tools", "port", "pid", "owner_pid", "root_device", "root_inode"}
    if (not isinstance(spec, dict) or set(spec) != required
            or spec["format"] != "ku-installed-private-pg-owner-v1" or spec["lane"] != lane
            or spec["owner_pid"] != os.getppid() or spec["root"] != str(root)
            or spec["data"] != str(root / "data") or spec["tools"] != str(tools.resolve())
            or spec["root_device"] != info.st_dev or spec["root_inode"] != info.st_ino
            or type(spec["port"]) is not int or not 1024 <= spec["port"] <= 65535
            or type(spec["pid"]) is not int or spec["pid"] <= 0):
        raise ValueError("private database owner identity differs")
    data = root / "data"
    pid_file = data / "postmaster.pid"
    if data.is_symlink() or pid_file.is_symlink():
        raise ValueError("private database owner paths must be plain")
    with pid_file.open("rb") as incoming:
        pid_bytes = incoming.read(8193)
    if len(pid_bytes) > 8192:
        raise ValueError("private database pid record exceeds bound")
    lines = pid_bytes.decode("utf-8").splitlines()
    if (len(lines) < 8 or lines[0] != str(spec["pid"]) or lines[1] != str(data)
            or lines[3] != str(spec["port"]) or lines[7].strip() != "ready"
            or os.getpgid(spec["pid"]) != spec["pid"] or os.getsid(spec["pid"]) != spec["pid"]):
        raise ValueError("private database owner is not the expected ready session")
    return spec


def run_tasks_example(ku, source, root, backend, sql, execute, environment, runtime_environment,
                      database_port, http_port, control_token, report, progress, *, tasks_async=False):
    """Exercise the example's actual requests against this fixture's own database."""
    schema = source.with_name("http_pg_schema.sql")
    report["schema_sha256"] = hashlib.sha256(schema.read_bytes()).hexdigest()
    sql(schema.read_text(encoding="utf-8"))
    (root / "http.addr").write_text(f"127.0.0.1:{http_port}", encoding="utf-8")
    (root / "db.conn").write_text(
        f"hostaddr=127.0.0.1 port={database_port} user=ku_accept dbname=postgres "
        "sslmode=disable application_name=ku_runtime_acceptance", encoding="utf-8")
    local_source = root / source.name
    shutil.copyfile(source, local_source)
    if backend == "run":
        launch = [ku, "run", local_source]
        report["source_removed_before_run"] = False
        report["executable_sha256"] = report["cli_sha256"]
    else:
        suffix = ".exe" if os.name == "nt" else ""
        binary = root / ("tasks-" + backend + suffix)
        backend_args = ["--backend", "runner"] if backend == "runner" else []
        progress("tasks:build", backend=backend)
        execute([ku, "build", "--verbose", "--release", *backend_args, local_source, "-o", binary],
                cwd=root, env=environment)
        report["checks"]["build"] = "passed"
        local_source.unlink()
        if (root / ".ku").is_dir():
            shutil.rmtree(root / ".ku")
        report["source_removed_before_run"] = True
        report["executable_sha256"] = hashlib.sha256(binary.read_bytes()).hexdigest()
        launch = [binary]

    def rows():
        return json.loads(sql("SELECT coalesce(json_agg(json_build_object('id', id, "
                              "'title', title) ORDER BY id), '[]'::json) FROM ku_tasks"))

    def request(method, path, expected, payload=None, deadline=None, token=None):
        connection = DeadlineHTTPConnection("127.0.0.1", http_port, deadline or time.monotonic() + 4)
        headers = {"Content-Type": "application/json"}
        if token is not None:
            headers["X-Ku-Control-Token"] = token
        try:
            connection.request(method, path, body=payload, headers=headers)
            response = connection.getresponse()
            body = response.read(32769)
            if len(body) > 32768:
                raise ValueError("task-list response exceeds the fixture bound")
            body = body.decode("utf-8")
            snapshot = body.replace(control_token, "<control-token>")[:512]
            report["last_request"] = dict(method=method, route=path, status=response.status, body_prefix=snapshot)
            try:
                body = json.loads(body)
            except ValueError:
                pass
            expected_statuses = expected if isinstance(expected, tuple) else (expected,)
            if response.status not in expected_statuses:
                raise AssertionError(f"{method} {path}: expected HTTP {expected}, got {response.status}")
            if path.startswith("/tasks") and response.headers.get_content_type() != "application/json":
                raise AssertionError("task-list response is missing its JSON content type")
            return (response.status, body) if isinstance(expected, tuple) else body
        finally:
            connection.close()

    def read(task_id):
        return request("GET", f"/tasks/{task_id}", 200)

    def create(title):
        created = request("POST", "/tasks", 201,
                          json.dumps({"title": title}, ensure_ascii=False).encode("utf-8"))
        if (not isinstance(created, dict) or type(created.get("id")) is not int
                or created["id"] <= 0 or created.get("title") != title):
            raise AssertionError("create did not return a database ID")
        expected = {"id": created["id"], "title": title}
        actual = read(created["id"])
        if actual != expected:
            raise AssertionError("GET did not return the inserted record")
        return created, actual

    def create_with_id(title, request_id, expected, deadline=None):
        payload = json.dumps({"title": title, "request_id": request_id}, ensure_ascii=False).encode("utf-8")
        return request("POST", "/tasks", expected, payload, deadline=deadline)

    if rows():
        raise AssertionError("task-list example must start with an empty private table")
    original = None
    keyed_task = None
    keyed_title = "同一项任务🙂"
    request_id = "ku-accept-shared-request"
    expected_rows = []
    for restart in (False, True):
        progress("tasks:restart" if restart else "tasks:start")
        with (root / "http.log").open("wb") as log:
            service = subprocess.Popen(launch, cwd=root, env=runtime_environment, stdout=log, stderr=log)
        try:
            deadline = time.monotonic() + 10
            while True:
                if service.poll() is not None:
                    raise RuntimeError(f"{backend} task-list service exited {service.returncode} during startup")
                try:
                    request("GET", "/tasks/10000000", 404, deadline=deadline)
                    break
                except OSError:
                    time.sleep(min(0.05, deadline_remaining(deadline)))
            if os.name == "nt":
                loaded = windows_loaded_libpq(service, runtime_environment, deadline)
                if loaded is None:
                    raise RuntimeError("could not observe task-list service's loaded libpq.dll")
                report.setdefault("libpq_modules", []).append(loaded)
            if restart:
                retained = read(original["id"])
                if retained != original:
                    raise AssertionError("restart lost the original PostgreSQL record")
                report["restart_read"] = retained
                if tasks_async:
                    if create_with_id(keyed_title, request_id, 200) != keyed_task:
                        raise AssertionError("restart lost the task-list request ID")
                    report["request_id_contract"]["restart_duplicate_status"] = 200
            else:
                report["checks"]["startup"] = "passed"
                request("POST", "/__ku/drain", 403)
                request("POST", "/__ku/drain", 403, token="invalid-control-token")
                report["checks"]["unauthorized_drain_rejected"] = "passed"
                created, original = create("整理任务🙂")
                expected_rows.append(original)
                report.update(created=created, read_back=original, initial_service_pid=service.pid)
                if rows() != [original]:
                    raise AssertionError("create did not insert exactly the acknowledged row")
                report["invalid_responses"] = {
                    "missing_title": request("POST", "/tasks", 400, b"{}"),
                    "wrong_title_type": request("POST", "/tasks", 400, b'{"title":17}'),
                    "embedded_nul": request("POST", "/tasks", 400, b'{"title":"left\\u0000right"}'),
                    "invalid_id": request("GET", "/tasks/not-an-id", 400),
                    "overflowing_id": request("GET", "/tasks/9223372036854775808", 400),
                    "absent_id": request("GET", "/tasks/10000000", 404),
                }
                expected_errors = {"missing_title": "invalid_title", "wrong_title_type": "invalid_title",
                                   "embedded_nul": "invalid_title", "invalid_id": "invalid_id",
                                   "overflowing_id": "invalid_id", "absent_id": "not_found"}
                if report["invalid_responses"] != {key: {"error": value} for key, value in expected_errors.items()}:
                    raise AssertionError("invalid requests did not return the expected error bodies")
                if rows() != [original]:
                    raise AssertionError("invalid requests changed the private database")
                report["checks"]["invalid_inputs_and_missing_id"] = "passed"

                if tasks_async:
                    for bad in (None, 17, "", "z" * 129, "left\x00right"):
                        if create_with_id(keyed_title, bad, 400) != {"error": "invalid_request_id"}:
                            raise AssertionError("invalid request ID returned the wrong error body")
                    deadline = time.monotonic() + 4
                    barrier = threading.Barrier(2)

                    def concurrent_create():
                        barrier.wait(deadline_remaining(deadline))
                        return create_with_id(keyed_title, request_id, (200, 201), deadline=deadline)

                    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as workers:
                        requests = [workers.submit(concurrent_create) for _ in range(2)]
                        outcomes = [future.result(timeout=deadline_remaining(deadline)) for future in requests]
                    outcomes.sort(key=lambda result: result[0])
                    if [status for status, _ in outcomes] != [200, 201] or outcomes[0][1] != outcomes[1][1]:
                        raise AssertionError(f"concurrent keyed create did not share one row: {outcomes!r}")
                    keyed_task = outcomes[0][1]
                    if type(keyed_task.get("id")) is not int or keyed_task.get("title") != keyed_title:
                        raise AssertionError(f"keyed task response was incorrect: {keyed_task!r}")
                    if create_with_id("另一个标题", request_id, 409) != {"error": "request_id_conflict"}:
                        raise AssertionError("same key with a different title did not return the conflict body")
                    expected_rows.append(keyed_task)
                    if rows() != expected_rows or read(keyed_task["id"]) != keyed_task:
                        raise AssertionError("keyed requests did not preserve exactly the acknowledged rows")
                    _, without_key = create(original["title"])
                    if without_key["id"] == original["id"]:
                        raise AssertionError("requests without IDs were deduplicated")
                    expected_rows.append(without_key)
                    report["request_id_contract"] = {
                        "concurrent_statuses": [status for status, _ in outcomes],
                        "shared_row_id": keyed_task["id"],
                        "mismatched_title_status": 409,
                        "unkeyed_row_ids": [original["id"], without_key["id"]],
                    }
                    report["checks"]["concurrent_optional_request_id"] = "passed"

                sql("ALTER TABLE ku_tasks RENAME TO ku_tasks_unavailable")
                try:
                    failure = request("POST", "/tasks", 503, b'{"title":"do not replay"}')
                    report["database_failure"] = {"status": 503, "body": failure}
                    if failure != {"error": "database_error"}:
                        raise AssertionError("database failure did not return the expected error body")
                finally:
                    sql("ALTER TABLE ku_tasks_unavailable RENAME TO ku_tasks")
                if service.poll() is not None or rows() != expected_rows:
                    raise AssertionError("database failure stopped the service or produced a write")
                _, recovered = create("数据库恢复🙂 ’ ' \\")
                expected_rows.append(recovered)
                report.update(recovered_write=recovered, recovery_service_pid=service.pid)
                report["checks"]["same_service_database_recovery"] = "passed"
                report["expected_rows"] = expected_rows

            began = time.monotonic()
            drain_deadline = began + 5
            request("POST", "/__ku/drain", 200, deadline=drain_deadline, token=control_token)
            wait_service_exit(service, drain_deadline)
            if service.returncode != 0:
                raise RuntimeError("task-list service did not drain normally")
            history = {}
            observe_database_connections(sql, history, maximum=0, began=began, deadline=drain_deadline)
            report.setdefault("normal_exits", []).append(dict(pid=service.pid, exit=0, database_sessions=0))
        finally:
            if service.poll() is None:
                service.kill()
                service.wait(timeout=5)
    report["final_rows"] = rows()
    if report["final_rows"] != report["expected_rows"]:
        raise AssertionError("database rows disagree with successfully acknowledged requests")
    report["checks"]["persisted_after_restart"] = "passed"


def run_typed_example(ku, source, root, sql, execute, environment, runtime_environment,
                      database_port, report, progress):
    """Run the same native-compatible source in all three installed entry points."""
    sql("CREATE TABLE ku_sync_typed_probe (number integer NOT NULL)")
    (root / "db.conn").write_text(
        f"hostaddr=127.0.0.1 port={database_port} user=ku_accept dbname=postgres "
        "sslmode=disable application_name=ku_runtime_acceptance", encoding="utf-8")
    local_source = root / source.name
    shutil.copyfile(source, local_source)
    suffix = ".exe" if os.name == "nt" else ""
    native, runner = root / ("typed-native" + suffix), root / ("typed-runner" + suffix)
    for backend, binary, flags in (("native", native, []), ("runner", runner, ["--backend", "runner"])):
        progress("typed:build", entry=backend)
        execute([ku, "build", "--verbose", "--release", *flags, local_source, "-o", binary],
                cwd=root, env=environment)
    cases = (("ku_run", [ku, "run", local_source]),
             ("native", [native]), ("runner", [runner]))
    report["typed_entries"] = {}
    for index, (entry, command) in enumerate(cases):
        progress("typed:execute", entry=entry)
        if index == 1:
            local_source.unlink()
            if (root / ".ku").is_dir():
                shutil.rmtree(root / ".ku")
            report["source_removed_before_run"] = True
        check = report["typed_entries"][entry] = {
            "executable_sha256": hashlib.sha256(command[0].read_bytes()).hexdigest(),
            "source_removed_before_run": not local_source.exists(),
        }
        def observe(process, deadline):
            check["libpq_module"] = windows_loaded_libpq(
                process, runtime_environment, min(deadline, time.monotonic() + 8))

        output = execute(command, cwd=root, env=runtime_environment,
                         observe_child=observe if os.name == "nt" else None)
        if output != "typed-pg-ok":
            raise AssertionError(f"{entry} did not finish the typed assertions")
        if os.name == "nt" and not check.get("libpq_module"):
            raise AssertionError(f"{entry}'s libpq.dll was not observed while running")
        rows = json.loads(sql("SELECT coalesce(json_agg(number), '[]'::json) FROM ku_sync_typed_probe"))
        if rows != [17] * (index + 1):
            raise AssertionError(f"{entry} did not execute one write despite the result type mismatch")
        began = time.monotonic()
        observe_database_connections(sql, {}, maximum=0, began=began, deadline=began + 5)
        check.update(status="passed", typed_output=output, mutation_rows=rows, remaining_database_sessions=0)
    report["checks"]["typed_values_and_detached_results"] = "passed"
    report["checks"]["typed_error_recovery_without_sql_replay"] = "passed"
    report["checks"]["typed_strict_reset_same_backend"] = "passed"


ASYNC_PG_WAIT_SQL = (
    "SELECT json_build_object('pid', pid, 'state', state, 'wait', wait_event_type, "
    "'event', wait_event, 'blockers', pg_blocking_pids(pid), "
    "'attempt', (SELECT last_value FROM ku_async_pg_attempt)) "
    "FROM pg_stat_activity WHERE application_name = 'ku_runtime_acceptance' "
    "AND wait_event_type = 'Lock' AND query LIKE 'WITH attempt AS MATERIALIZED%'"
)
ASYNC_PG_LOCK_OWNER_SQL = (
    "SELECT pid FROM pg_locks WHERE locktype = 'advisory' AND granted "
    "AND classid = 197208 AND objid = 2 AND objsubid = 2"
)
ASYNC_PG_HANDLER_TIMEOUT_SECONDS = 3


def observe_until(sql, statement, predicate, deadline):
    """Read the state itself before advancing. Poll cadence is not a witness."""
    while True:
        deadline_remaining(deadline)
        observation = sql(statement, deadline=deadline)
        if predicate(observation):
            return observation
        time.sleep(min(0.025, deadline_remaining(deadline)))


@contextmanager
def async_pg_lock(psql, cwd, sql, environment):
    """An independent psql owns the transaction and releases it in all paths."""
    with (cwd / "async-pg-lock.log").open("wb") as log:
        process = subprocess.Popen(psql, cwd=cwd, env=environment, stdin=subprocess.PIPE,
                                   stdout=log, stderr=log, text=True)
        try:
            process.stdin.write("BEGIN;\nSELECT pg_advisory_xact_lock(197208, 2);\n")
            process.stdin.flush()
            holder = observe_until(sql, ASYNC_PG_LOCK_OWNER_SQL, str.isdecimal, time.monotonic() + 5)
            yield int(holder)
        finally:
            try:
                if process.poll() is None:
                    process.stdin.write("ROLLBACK;\n\\q\n")
                    process.stdin.flush()
            finally:
                process.stdin.close()
                try:
                    process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=3)


def async_pg_response(connection):
    response = connection.getresponse()
    data = response.read(32769)
    if len(data) > 32768:
        raise ValueError("async PG example response exceeds the fixture bound")
    return response.status, data.decode("utf-8")


def run_async_pg_example(ku, source, root, sql, execute, psql, environment, runtime_environment, tool_environment,
                         database_port, http_port, control_token, report, progress):
    """Exercise a real pool-one async query without guessing when PostgreSQL is waiting."""
    sql("CREATE SEQUENCE ku_async_pg_attempt")
    (root / "db.conn").write_text(
        f"hostaddr=127.0.0.1 port={database_port} user=ku_accept dbname=postgres "
        "sslmode=disable application_name=ku_runtime_acceptance", encoding="utf-8")
    (root / "http.addr").write_text(f"127.0.0.1:{http_port}", encoding="utf-8")
    local_source = root / source.name
    shutil.copyfile(source, local_source)
    suffix = ".exe" if os.name == "nt" else ""
    native, runner = root / ("async-native" + suffix), root / ("async-runner" + suffix)
    for entry, binary, flags in (("native", native, []), ("runner", runner, ["--backend", "runner"])):
        progress("async-example:build", entry=entry)
        execute([ku, "build", "--verbose", "--release", *flags, local_source, "-o", binary],
                cwd=root, env=environment)

    def request(path, expected=200, *, method="GET", deadline=None, control=False):
        connection = DeadlineHTTPConnection("127.0.0.1", http_port, deadline or time.monotonic() + 4)
        try:
            headers = {"X-Ku-Control-Token": control_token} if control else {}
            connection.request(method, path, headers=headers)
            status, body = async_pg_response(connection)
            report["last_request"] = {"route": path, "method": method, "status": status,
                                      "body_prefix": body.replace(control_token, "<control-token>")[:512]}
            if status != expected:
                raise AssertionError(f"{path} returned HTTP {status}, expected {expected}")
            return body
        finally:
            connection.close()

    def record(scenario, name):
        scenario["event_order"].append(name)
        scenario["event_monotonic"][name] = time.monotonic()

    cases = (("ku_run", [ku, "run", local_source]), ("native", [native]), ("runner", [runner]))
    report["async_entries"] = {}
    failures = []
    for index, (entry, command) in enumerate(cases):
        progress("async-example:start", entry=entry)
        if index == 1:
            local_source.unlink()
            if (root / ".ku").is_dir():
                shutil.rmtree(root / ".ku")
            report["source_removed_before_run"] = True
        current = report["async_entries"][entry] = {
            "executable_sha256": hashlib.sha256(command[0].read_bytes()).hexdigest(),
            "source_removed_before_run": not local_source.exists(),
            "scenarios": {},
        }
        sql("ALTER SEQUENCE ku_async_pg_attempt RESTART WITH 1")
        logs = root / f"async-{entry}.log"
        with logs.open("wb") as log:
            service = subprocess.Popen(command, cwd=root, env=runtime_environment, stdout=log, stderr=log)
        try:
            ready_deadline = time.monotonic() + 10
            while True:
                if service.poll() is not None:
                    raise RuntimeError(f"{entry} service exited {service.returncode} during startup")
                try:
                    if request("/light", deadline=ready_deadline) != "light-ready":
                        raise AssertionError("lightweight route returned an unexpected response")
                    break
                except OSError:
                    time.sleep(min(0.025, deadline_remaining(ready_deadline)))
            if os.name == "nt":
                current["libpq_module"] = windows_loaded_libpq(service, runtime_environment, ready_deadline)
                if not current["libpq_module"]:
                    raise AssertionError("could not identify the actual loaded libpq.dll")
            baseline = json.loads(request("/probe"))
            expected_pid = baseline["pid"]
            for ordinal, phase in enumerate(("normal", "cancel", "deadline"), 1):
                progress("async-example:waiting", entry=entry, scenario=phase)
                scenario = current["scenarios"][phase] = {
                    "event_order": [], "event_monotonic": {},
                }
                connection = DeadlineHTTPConnection("127.0.0.1", http_port, time.monotonic() + 10)
                try:
                    with async_pg_lock(psql, root, sql, tool_environment) as holder:
                        record(scenario, "lock_acquired")
                        launched = time.monotonic()
                        expiry = launched + ASYNC_PG_HANDLER_TIMEOUT_SECONDS
                        connection.request("GET", f"/wait/{phase}")
                        witness = observe_until(sql, ASYNC_PG_WAIT_SQL, bool, expiry)
                        wait = json.loads(witness)
                        if (wait["blockers"] != [holder] or wait["pid"] != expected_pid
                                or wait["attempt"] != ordinal or wait["state"] != "active"):
                            raise AssertionError(f"{phase} lock witness is inconsistent: {wait}")
                        scenario["postgres_wait"] = wait
                        scenario["holder_pid"] = holder
                        record(scenario, "postgres_wait")
                        if request("/light", deadline=expiry) != "light-ready":
                            raise AssertionError("lightweight request failed during confirmed PG wait")
                        record(scenario, "lightweight_completed")
                        if sql(ASYNC_PG_LOCK_OWNER_SQL, deadline=expiry) != str(holder):
                            raise AssertionError("lightweight request finished after the control lock released")
                        if entry == "native":
                            metrics = json.loads(request("/__ku/metrics", deadline=expiry, control=True))
                            net_wait = metrics["task_blocking"]["net_wait"]
                            if net_wait < 1:
                                raise AssertionError("native Task network wait was not observed")
                            scenario["native_task_net_wait"] = net_wait
                        if phase == "cancel":
                            linger = struct.pack("HH" if os.name == "nt" else "ii", 1, 0)
                            connection.sock.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, linger)
                            connection.close()
                            record(scenario, "client_reset")
                        if phase == "deadline":
                            status, body = async_pg_response(connection)
                            scenario["response"] = {"status": status, "body_prefix": body[:512]}
                            if status != 504:
                                raise AssertionError(f"waiting request returned {status}, expected handler expiry")
                            record(scenario, "deadline_elapsed")
                        if phase != "normal":
                            # The old transaction is still locked. A successor on
                            # the same lease is valid only after retiring its old
                            # result. The cancel path has to beat the original D.
                            recovery_deadline = expiry if phase == "cancel" else time.monotonic() + 5
                            next_request = json.loads(request("/probe", deadline=recovery_deadline))
                            scenario["successor"] = next_request
                            expected_pid = next_request["pid"]
                            if next_request["setting"] != baseline["setting"]:
                                raise AssertionError("successor got a modified session")
                            scenario["disposition"] = ("reused_after_cleanup" if expected_pid == wait["pid"]
                                                       else "evicted_then_reconnected")
                            if sql(ASYNC_PG_LOCK_OWNER_SQL, deadline=recovery_deadline) != str(holder):
                                raise AssertionError("successor completed after the control lock released")
                            record(scenario, "recovery_completed")
                    record(scenario, "released")
                    if phase == "normal":
                        status, body = async_pg_response(connection)
                        result = json.loads(body)
                        if (status != 200 or result["label"] != "normal" or result["pid"] != expected_pid
                                or result["attempt"] != ordinal or result["setting"] == baseline["setting"]):
                            raise AssertionError(f"normal unlock did not deliver the expected row: {status}, {body}")
                        scenario["response"] = result
                        record(scenario, "normal_result")
                        if json.loads(request("/probe")) != baseline:
                            raise AssertionError("successful query did not reset and return the same connection")
                finally:
                    connection.close()
            typed = json.loads(request("/typed"))
            if typed != {"integer": 17, "text": "中文🙂", "pid": expected_pid, "absent": True}:
                raise AssertionError(f"typed successor did not preserve its declared type and NULL: {typed}")
            current["typed_successor"] = typed
            attempts = sql("SELECT last_value FROM ku_async_pg_attempt")
            if attempts != "3":
                raise AssertionError(f"expected three submitted lock queries without replay, observed {attempts}")
            current["query_submissions"] = int(attempts)
            began = time.monotonic()
            drain_deadline = began + 5
            request("/__ku/drain", method="POST", deadline=drain_deadline, control=True)
            wait_service_exit(service, drain_deadline)
            if service.returncode != 0:
                raise AssertionError("async service did not exit normally")
            deliveries = [line for line in logs.read_text(encoding="utf-8").splitlines()
                          if line.startswith("pg-delivered:")]
            if deliveries != ["pg-delivered:normal"]:
                raise AssertionError(f"handler resumed with a late result, or delivered twice: {deliveries}")
            current["deliveries"] = deliveries
            observe_database_connections(sql, {}, maximum=0, began=began, deadline=drain_deadline)
            current.update(status="passed", remaining_database_sessions=0)
        except Exception as error:
            current.update(status="failed", failure=str(error)[:512],
                           last_request=dict(report.get("last_request", {})))
            with logs.open("rb") as log:
                log.seek(max(0, log.seek(0, os.SEEK_END) - 2048))
                current["service_log_tail"] = log.read(2048).decode("utf-8", errors="replace").replace(
                    control_token, "<control-token>")
            failures.append(entry)
        finally:
            if service.poll() is None:
                service.kill()
                service.wait(timeout=5)
            # A failed entry still cannot leave a live session for the next.
            began = time.monotonic()
            observe_database_connections(sql, {}, maximum=0, began=began, deadline=began + 5)
            progress("async-example:finished", entry=entry, status=current.get("status"))
    if failures:
        raise AssertionError(f"async PG acceptance failed for {', '.join(failures)}")
    report["checks"]["async_pg_ordered_wait_cancel_deadline_recovery"] = "passed"


def run_pool_wait_example(ku, source, root, sql, execute, psql, environment, runtime_environment,
                          tool_environment, proxy, http_port, control_token, report, progress):
    """Native H→W→N with one lease, proved by PG, pool and frontend-wire observations."""
    sql("CREATE TABLE ku_pool_cancelled (label text PRIMARY KEY)")
    ordinary_setting = sql("SHOW work_mem")
    (root / "db.conn").write_text(
        f"hostaddr=127.0.0.1 port={proxy.port} user=ku_accept dbname=postgres "
        "sslmode=disable gssencmode=disable application_name=ku_runtime_acceptance", encoding="utf-8")
    (root / "http.addr").write_text(f"127.0.0.1:{http_port}", encoding="utf-8")
    local_source = root / source.name
    shutil.copyfile(source, local_source)
    binary = root / ("pool-wait.exe" if os.name == "nt" else "pool-wait")
    progress("pool-wait:build")
    execute([ku, "build", "--verbose", "--release", local_source, "-o", binary],
            cwd=root, env=environment)
    local_source.unlink()
    if (root / ".ku").is_dir():
        shutil.rmtree(root / ".ku")
    report["source_removed_before_run"] = True
    report["executable_sha256"] = hashlib.sha256(binary.read_bytes()).hexdigest()

    def request(path, *, control=False, method="GET", deadline=None):
        connection = DeadlineHTTPConnection("127.0.0.1", http_port, deadline or time.monotonic() + 4)
        with closing(connection):
            headers = {"X-Ku-Control-Token": control_token} if control else {}
            connection.request(method, path, headers=headers)
            status, body = async_pg_response(connection)
            report["last_request"] = {"route": path, "status": status}
            if status != 200:
                raise AssertionError(f"{path} returned HTTP {status}")
            return body

    def metrics(deadline):
        current = json.loads(request("/__ku/metrics", control=True, deadline=deadline))
        database = current["database"]
        return {name: database[name] for name in
                ("pg_client_waiters", "pg_client_active_slots", "pending_operations", "pending_bytes",
                 "pg_client_acquire_timeouts", "pg_client_metrics_valid")} | {
                    "peer_reset": current["errors"]["counts"]["peer_reset"],
                    "net_wait": current["task_blocking"]["net_wait"],
                }

    def counts_waiting(active, waiting, deadline, predicate=None):
        return observe_until(lambda _, deadline: metrics(deadline), "", lambda m: (
            m["pg_client_metrics_valid"] and m["pg_client_active_slots"] == active
            and m["pg_client_waiters"] == waiting and m["pending_operations"] == active + waiting
            and (predicate is None or predicate(m))
        ), deadline)

    logs = root / "pool-wait.log"
    with logs.open("wb") as stream:
        service = subprocess.Popen([binary], cwd=root, env=runtime_environment, stdout=stream, stderr=stream)
    try:
        start_deadline = time.monotonic() + 10
        while True:
            if service.poll() is not None:
                raise RuntimeError(f"native pool-wait service exited {service.returncode} during startup")
            try:
                assert request("/light", deadline=start_deadline) == "ready"
                break
            except OSError:
                time.sleep(min(0.025, deadline_remaining(start_deadline)))
        if os.name == "nt":
            report["libpq_module"] = windows_loaded_libpq(service, runtime_environment, start_deadline)
            if not report["libpq_module"]:
                raise AssertionError("could not identify the actual loaded libpq.dll")
        report["pool_wait"] = {}
        wire_prefix = []
        wait_sql = (
            "SELECT json_build_object('pid', pid, 'blockers', pg_blocking_pids(pid)) FROM pg_stat_activity "
            "WHERE application_name='ku_runtime_acceptance' AND wait_event_type='Lock' AND query LIKE '%/* ku_pool_h */'"
        )
        for case in ("cancel", "acquire_deadline"):
            progress("pool-wait:scenario", scenario=case)
            row = report["pool_wait"][case] = {"event_order": []}
            order = row["event_order"]
            deadline = time.monotonic() + 8
            with closing(DeadlineHTTPConnection("127.0.0.1", http_port, deadline)) as holder, \
                 closing(DeadlineHTTPConnection("127.0.0.1", http_port, deadline)) as waiter, \
                 closing(DeadlineHTTPConnection("127.0.0.1", http_port, deadline)) as successor:
                with async_pg_lock(psql, root, sql, tool_environment) as locker_pid:
                    holder_deadline = time.monotonic() + ASYNC_PG_HANDLER_TIMEOUT_SECONDS
                    holder.request("GET", "/hold")
                    observed = json.loads(observe_until(sql, wait_sql, bool, holder_deadline))
                    assert observed["blockers"] == [locker_pid], observed
                    row["postgres_holder"] = observed
                    row["h_lent"] = counts_waiting(1, 0, holder_deadline, lambda m: m["net_wait"] > 0)
                    order.append("H_waits_with_lease")
                    waiter.request("POST", "/cancelled")
                    row["w_queued"] = counts_waiting(1, 1, holder_deadline)
                    order.append("W_queued")
                    if case == "acquire_deadline":
                        # Space the two admissions within the fixed 1s acquire
                        # allowance so N still has slack when W's expires. The
                        # following two-waiter snapshot is the queue witness.
                        time.sleep(0.45)
                    successor.request("GET", "/successor")
                    row["w_n_queued"] = counts_waiting(1, 2, holder_deadline)
                    order.append("N_queued_behind_W")
                    assert request("/light", deadline=holder_deadline) == "ready"
                    order.append("light_completed")
                    assert proxy.frontend_probe.snapshot() == wire_prefix + [{"label": "H", "message": "P"}]
                    if case == "cancel":
                        waiter.sock.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER,
                                               struct.pack("HH" if os.name == "nt" else "ii", 1, 0))
                        waiter.close()
                        terminal = "peer_reset"
                    else:
                        status, payload = async_pg_response(waiter)
                        assert (status, payload) == (200, "error:acquire_timeout"), (status, payload)
                        row["w_response"] = payload
                        terminal = "pg_client_acquire_timeouts"
                    row["w_retired"] = counts_waiting(1, 1, holder_deadline, lambda m: (
                        m[terminal] == row["w_n_queued"][terminal] + 1
                        and 0 < m["pending_bytes"] < row["w_n_queued"]["pending_bytes"]
                    ))
                    row["w_terminal_counter"] = terminal
                    order.append("W_terminal_and_refunded")
                    row["wire_before_release"] = proxy.frontend_probe.snapshot()
                    assert row["wire_before_release"] == wire_prefix + [{"label": "H", "message": "P"}]
                    assert sql(ASYNC_PG_LOCK_OWNER_SQL, deadline=holder_deadline) == str(locker_pid)
                order.append("H_control_lock_released")
                h_status, h_body = async_pg_response(holder)
                n_status, n_body = async_pg_response(successor)
                h_result, n_result = json.loads(h_body), json.loads(n_body)
                assert (h_status, n_status) == (200, 200)
                assert h_result["text"] == "holder" and h_result["pid"] == observed["pid"]
                assert h_result["setting"] != ordinary_setting
                assert n_result == {"text": "successor-n", "pid": observed["pid"], "setting": ordinary_setting}
                row["h_result"], row["n_result"] = h_result, n_result
                order.append("N_original_request_completed")
            row["settled"] = counts_waiting(0, 0, deadline, lambda m: m["pending_bytes"] == 0)
            wire_prefix.extend({"label": label, "message": "P"} for label in ("H", "reset", "N", "reset"))
            row["wire"] = proxy.frontend_probe.snapshot()
            assert row["wire"] == wire_prefix, row["wire"]
            assert sql("SELECT count(*) FROM ku_pool_cancelled") == "0"
            row["w_rows"] = 0
        began = time.monotonic()
        drain_deadline = began + 5
        request("/__ku/drain", control=True, method="POST", deadline=drain_deadline)
        wait_service_exit(service, drain_deadline)
        assert service.returncode == 0
        assert "unexpected-w-delivery" not in logs.read_text(encoding="utf-8")
        observe_database_connections(sql, {}, maximum=0, began=began, deadline=drain_deadline)
        assert proxy.frontend_probe.snapshot() == wire_prefix
        report["remaining_database_sessions"] = 0
        report["checks"]["native_pool_waiter_retires_and_successor_progresses_without_replay"] = "passed"
    finally:
        if service.poll() is None:
            service.kill()
            service.wait(timeout=5)
        if logs.is_file():
            with logs.open("rb") as stream:
                stream.seek(max(0, stream.seek(0, os.SEEK_END) - 2048))
                report["service_log_tail"] = stream.read(2048).decode("utf-8", errors="replace").replace(
                    control_token, "<control-token>")


def run_lane(args, lane, on_checkpoint=None):
    ku = args.ku.resolve()
    tasks_example = lane == "tasks" or lane in TASK_EXAMPLE_LANES
    typed_example = lane == "typed"
    async_example = lane == "async-example"
    pool_wait_example = lane == "pool-wait"
    tasks_backend = lane.removeprefix("tasks-") if lane in TASK_EXAMPLE_LANES else getattr(args, "tasks_backend", None) or "native"
    tasks_async = getattr(args, "tasks_async", False)
    prefix = 'http_pg_installed_contract' if getattr(args, 'installed_contracts', False) else 'http_pg_lifecycle'
    filename = prefix + ('' if lane == 'sync' else '_async') + '.ku'
    source = Path(__file__).resolve().parents[1] / "fixtures" / filename
    if tasks_example:
        filename = "http_pg_async.ku" if tasks_async else "http_pg.ku"
        source = Path(__file__).resolve().parents[2] / "examples" / filename
    elif typed_example:
        filename = "pg_sync_installed_typed.ku"
        source = Path(__file__).resolve().parents[1] / "fixtures" / filename
    elif async_example:
        filename = "pg_async_installed_wait.ku"
        source = Path(__file__).resolve().parents[1] / "fixtures" / filename
    elif pool_wait_example:
        filename = "pg_async_pool_wait.ku"
        source = Path(__file__).resolve().parents[1] / "fixtures" / filename
    report = {"platform": os.uname().sysname if hasattr(os, "uname") else os.name,
              "lane": lane, "fixture": filename,
              "event_loops": args.loops, "database_retry": False,
              "cli_sha256": hashlib.sha256(ku.read_bytes()).hexdigest(),
              "fixture_sha256": hashlib.sha256(source.read_bytes()).hexdigest(),
              "parameters": {"blocking_threads": 8, "database_connections": 4,
                             "native_c_profile": args.profile,
                             "database_waiters": 8, "database_pending_bytes": 1048576,
                             "acquire_timeout_ms": 100, "query_timeout_ms": 150, "handler_timeout_ms": 2000,
                             "fault_recovery_deadline_seconds": 5,
                             "session_retirement_max_observations": 8,
                             "session_retirement_contract": "pressure session observations share the original join-to-recovery 5s window; drain, process exit and zero-session observations share one 5s window from the drain request; client close does not confirm remote query termination",
                             "disconnect_recovery_max_new_reads": 8,
                             "disconnect_recovery_intermediate_errors": ["query_error", "execution_unknown", "acquire_timeout"],
                             "post_fault_recovery_contract": "fresh reads within the existing 5s/8-read bound; first read need not succeed; window starts at original fault response completion and includes checkpoints and write-side-effect checks",
                             "http_client_connection_policy": "eight persistent clients, no failed-request replay" if args.performance_seconds else "one connection per isolated fault request",
                             "database_transport": "direct Ku/libpq to private PostgreSQL; no fault proxy" if args.performance_seconds else "private Python fault proxy, capacity eight connections",
                             "tls": "disabled only inside isolated loopback fixture"},
              "checks": {}, "status": "running"}
    if tasks_example:
        report["backend"] = tasks_backend
        report["parameters"] = {
            "build_profile": args.profile if tasks_backend != "run" else None, "blocking_threads": 8,
            "database_connections": 4, "database_waiters": 8, "database_pending_bytes": 1048576,
            "connect_timeout_ms": 5000, "acquire_timeout_ms": 5000, "query_timeout_ms": 30000,
            "database_transport": "direct loopback to private PostgreSQL",
            "tls": "disabled only inside isolated loopback fixture",
        }
    elif typed_example:
        report["parameters"] = {"build_profile": args.profile,
                                "database_transport": "direct loopback to private PostgreSQL",
                                "tls": "disabled only inside isolated loopback fixture"}
    elif async_example or pool_wait_example:
        report["parameters"] = {
            "build_profile": args.profile, "database_connections": 1, "database_waiters": 2 if pool_wait_example else 1,
            "handler_timeout_ms": 1000 * ASYNC_PG_HANDLER_TIMEOUT_SECONDS,
            "database_transport": ("private PostgreSQL via bounded frontend-wire observer" if pool_wait_example
                                   else "direct loopback to private PostgreSQL"),
            "tls": "disabled only inside isolated loopback fixture",
        }
    def progress(phase, **details):
        if phase.startswith(("http:", "fault:", "tasks:", "typed:", "async-example:", "pool-wait:")):
            report["acceptance_phase"] = phase
        checkpoint(report, args.output, phase, **details)
        if on_checkpoint is not None:
            on_checkpoint(report)

    def execute(arguments, **kwargs):
        try:
            return run(arguments, progress=progress, **kwargs)
        except BaseException as error:
            if getattr(error, "fixture_tool_tree_cleanup", None) is ToolTreeCleanup.UNCONFIRMED:
                report["tool_tree_cleanup_confirmed"] = False
            raise

    progress("fixture:starting")
    configured_tools = os.environ.get('KU_PG_TOOL_DIR')
    pg_config = str(Path(configured_tools) / 'pg_config.exe') if configured_tools else shutil.which("pg_config") or "pg_config"
    tools = Path(execute([pg_config, "--bindir"]))
    suffix = ".exe" if os.name == "nt" else ""
    for name in ["initdb", "pg_ctl", "psql"]:
        if not (tools / (name + suffix)).is_file():
            raise RuntimeError(f"missing PostgreSQL server tool: {name}")
    external_owner = installed_database_owner(args, lane, tools)
    report["database_process_owner"] = ("outer installed-archive verifier" if external_owner else "this fixture")
    if external_owner:
        report["database_owner_pid"] = external_owner["pid"]
    with tempfile.TemporaryDirectory(prefix="ku-http-pg-acceptance-") as temporary:
        root = Path(temporary)
        database_port, http_port = port(), port()
        data = Path(external_owner["data"]) if external_owner else root / "data"
        if external_owner:
            database_port = external_owner["port"]
        service = None
        request = None
        proxy = None
        control_token = None
        started = False
        logs = root / "http.log"
        try:
            progress("fixture-acl:starting")
            prepare_windows_pg_directory(root, report)
            progress("fixture-acl:finished")
            environment = os.environ | {"KU_EVENT_LOOPS": str(args.loops), "KU_BLOCKING_THREADS": "8",
                                        "KU_DB_MAX_CONNECTIONS": "4", "KU_DB_MAX_WAITERS": "8",
                                        "KU_DB_MAX_PENDING_BYTES": "1048576"}
            if tasks_example or typed_example or async_example or pool_wait_example:
                environment = {key: value for key, value in environment.items() if not key.upper().startswith("PG")}
            control_token = os.urandom(24).hex()
            environment["KU_SERVICE_CONTROL_TOKEN"] = control_token
            if os.name == "posix" and not args.performance_seconds:
                # A terminated compiler cannot run its Rust destructors.
                # Keep link staging and lock files inside this disposable lane.
                environment["TMPDIR"] = str(root)
            configure_runtime = (typed_example or async_example or pool_wait_example
                                 or (tasks_example and (tasks_backend != "native" or os.name == "nt")))
            if configure_runtime and not environment.get("KU_PG_RUNTIME_DIR"):
                runtime_dir = tools if os.name == "nt" else Path(execute([pg_config, "--libdir"]))
                environment["KU_PG_RUNTIME_DIR"] = str(runtime_dir.resolve(strict=True))
            if (typed_example or async_example or pool_wait_example) and os.name != "nt":
                runtime_dir = Path(environment["KU_PG_RUNTIME_DIR"])
                link_name, versioned_name = (("libpq.dylib", "libpq.5.dylib")
                                             if sys.platform == "darwin" else ("libpq.so", "libpq.so.5"))
                linker_lib = runtime_dir / link_name
                runner_lib = runtime_dir / versioned_name
                if runner_lib.is_file() and not linker_lib.samefile(runner_lib):
                    raise ValueError("native and Runner selected different libpq providers")
                provider = linker_lib.resolve(strict=True)
                report["libpq_provider"] = {"path": str(provider),
                                            "sha256": hashlib.sha256(provider.read_bytes()).hexdigest()}
                # Bound the native linker's inspection to the selected provider
                # even when pg_config reports a shared system library directory.
                private_lib = root / "example-libpq-link"
                private_lib.mkdir()
                (private_lib / link_name).symlink_to(provider)
                (private_lib / versioned_name).symlink_to(provider)
                environment["KU_PG_LIB"] = str(private_lib)
            if not environment.get("KU_PG_LIB"):
                libdir = Path(execute([pg_config, "--libdir"]))
                library = next((libdir / name for name in ["libpq.dylib", "libpq.so", "libpq.lib", "libpq.dll.a"]
                                if (libdir / name).is_file()), None)
                if library is None:
                    raise RuntimeError("pg_config directory has no supported libpq shared/import library")
                private_lib = root / "libpq-link"
                private_lib.mkdir()
                if os.name == "nt":
                    shutil.copy2(library, private_lib / library.name)
                else:
                    (private_lib / library.name).symlink_to(library.resolve())
                environment["KU_PG_LIB"] = str(private_lib)
            environment["PGCLIENTENCODING"] = "UTF8"
            runtime_environment = windows_pg_runtime_environment(environment, report)
            if environment.get('KU_PG_PRIVATE_MANIFEST'):
                tool_environment = dict(runtime_environment, PATH=str(tools) + os.pathsep + runtime_environment['PATH'])
            else:
                environment["PATH"] = str(tools) + os.pathsep + environment.get("PATH", "")
                runtime_environment = environment
                tool_environment = environment
            if external_owner is None:
                execute([tools / "initdb", "-D", data, "-U", "ku_accept", "--auth-local=trust",
                     "--auth-host=trust", "--encoding=UTF8", "--locale=C", "--no-instructions"], env=tool_environment)
                options = f"-h 127.0.0.1 -p {database_port} -c max_connections=24 -c shared_buffers=16MB"
                if os.name != "nt":
                    options += f' -k "{root}"'
                execute([tools / "pg_ctl", "-D", data, "-l", root / "postgres.log", "-w", "-t", "20", "start", "-o", options], env=tool_environment)
                started = True

            psql = [tools / ("psql" + suffix), "-X", "-A", "-t", "-v", "ON_ERROR_STOP=1",
                    "-h", "127.0.0.1", "-p", str(database_port), "-U", "ku_accept", "-d", "postgres"]

            def sql(statement, deadline=None):
                budget = {}
                if deadline is not None:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        raise TimeoutError("database observation deadline expired before psql launch")
                    budget = {"timeout_seconds": min(60, remaining), "deadline": deadline}
                value = execute([*psql, "-c", statement], env=tool_environment, **budget)
                if deadline is not None and time.monotonic() >= deadline:
                    raise TimeoutError("database observation returned after its absolute deadline")
                return value

            def check_connection_retirement(history_field, count_field, activity_field,
                                            maximum, began, deadline, observations):
                history = {}
                report[history_field] = history
                try:
                    return observe_database_connections(
                        sql, history, maximum=maximum, began=began, deadline=deadline,
                        max_observations=observations,
                        progress=lambda index: progress("http:session-retirement", stage=history_field,
                                                        observation=index))
                finally:
                    samples = history.get("observations", [])
                    if samples and "count" in samples[0]:
                        first = samples[0]
                        # Keep the first measured count and its bounded state
                        # sample even if later observations confirm retirement.
                        report[count_field] = first["count"]
                        if first["count"] > maximum:
                            report[activity_field] = {**first, "observed_count": first["count"],
                                                      "row_limit": 24, "query_prefix_characters": 128}

            report["postgres_version"] = sql("SHOW server_version")
            if tasks_example:
                run_tasks_example(ku, source, root, tasks_backend, sql, execute, environment, runtime_environment,
                                  database_port, http_port, control_token, report, progress, tasks_async=tasks_async)
                report["status"] = "passed"
                return report
            if typed_example:
                run_typed_example(ku, source, root, sql, execute, environment, runtime_environment,
                                  database_port, report, progress)
                report["status"] = "passed"
                return report
            if async_example:
                run_async_pg_example(ku, source, root, sql, execute, psql, environment, runtime_environment,
                                     tool_environment, database_port, http_port, control_token, report, progress)
                report["status"] = "passed"
                return report
            if pool_wait_example:
                proxy = DatabaseProxy(database_port, PoolWaitWireProbe())
                run_pool_wait_example(ku, source, root, sql, execute, psql, environment, runtime_environment,
                                      tool_environment, proxy, http_port, control_token, report, progress)
                report["status"] = "passed"
                return report
            sql("CREATE TABLE ku_events(id text PRIMARY KEY, payload text NOT NULL)")
            # Fault injection needs a protocol proxy. Read-only performance
            # measures the actual Ku/libpq/PostgreSQL path and must not include
            # a Python forwarder competing with its own HTTP load generator.
            proxy = None if args.performance_seconds else DatabaseProxy(database_port)
            connection_port = database_port if proxy is None else proxy.port
            (root / "db.conn").write_text(f"hostaddr=127.0.0.1 port={connection_port} user=ku_accept dbname=postgres sslmode=disable application_name=ku_runtime_acceptance", encoding="utf-8")
            (root / "http.addr").write_text(f"127.0.0.1:{http_port}", encoding="utf-8")
            local_source = root / "service.ku"
            shutil.copyfile(source, local_source)
            executable = root / ("service.exe" if os.name == "nt" else "service")
            build_start = time.monotonic()
            execute([ku, "build", "--verbose", "--backend", "c", "--profile", args.profile, local_source, "-o", executable], cwd=root, env=environment)
            report["build_seconds"] = time.monotonic() - build_start
            if getattr(args, 'installed_contracts', False):
                local_source.unlink()
                if (root / '.ku').exists():
                    shutil.rmtree(root / '.ku', ignore_errors=False)
                report['source_removed_before_run'] = not local_source.exists() and not (root / '.ku').exists()
            with logs.open("wb") as log:
                service = subprocess.Popen([executable], cwd=root, env=runtime_environment, stdout=log, stderr=log)

            request_lock = threading.Lock()

            def request(path, method="GET", control=False, persistent=None, phase=None, deadline=None):
                entered = time.monotonic()
                phase = (phase or report.get("acceptance_phase", "http:unknown"))[:128]
                observation = {"phase": phase, "route": path[:256], "method": method[:16], "status": None,
                               "body_prefix": None, "started_monotonic": entered}
                with request_lock:
                    if not args.performance_seconds:
                        observation["sequence"] = report.get("request_observations_total", 0) + 1
                        report["request_observations_total"] = observation["sequence"]
                    report["last_request"] = dict(observation)
                if deadline is not None and persistent is not None:
                    raise ValueError("absolute recovery deadline requires a distinct new connection")
                request_deadline = None if deadline is None else min(entered + 4, deadline)
                if request_deadline is not None:
                    observation["absolute_deadline_monotonic"] = request_deadline
                connection = persistent or (http.client.HTTPConnection("127.0.0.1", http_port, timeout=4)
                    if request_deadline is None else DeadlineHTTPConnection("127.0.0.1", http_port, request_deadline))
                try:
                    headers = {"X-Ku-Control-Token": control_token} if control else {}
                    if persistent is not None:
                        headers["Connection"] = "keep-alive"
                    connection.request(method, path, headers=headers)
                    response = connection.getresponse()
                    observation["status"] = response.status
                    raw_body = response.read(1024 * 1024)
                    prefix = raw_body.replace(control_token.encode("ascii"), b"<control-token>")[:2048]
                    observation.update(body_prefix=prefix.decode("utf-8", errors="replace").replace(control_token, "<control-token>"),
                                       body_prefix_raw_bytes=min(len(raw_body), 2048),
                                       body_bytes=len(raw_body), body_prefix_truncated=len(raw_body) > 2048)
                    body = raw_body.decode()
                    if request_deadline is not None:
                        # Buffered data may need no additional socket read.
                        # Completion, decoding and scheduling still consume the
                        # same absolute budget; late success is never accepted.
                        deadline_remaining(request_deadline)
                    if response.status != 200:
                        raise RuntimeError(f"HTTP {response.status}: {observation['body_prefix']}")
                    return body
                except Exception as error:
                    observation["exception"] = f"{type(error).__name__}: {error}".replace(control_token, "<control-token>")[:2048]
                    raise
                finally:
                    if persistent is None:
                        connection.close()
                    observation["finished_monotonic"] = time.monotonic()
                    observation["elapsed_seconds"] = observation["finished_monotonic"] - entered
                    with request_lock:
                        report["last_request"] = dict(observation)
                        if not args.performance_seconds:
                            # Keep bounded fault evidence without adding disk I/O
                            # to the separate read-throughput measurement.
                            history = report.setdefault("request_observations", [])
                            history.append(dict(observation))
                            del history[:-32]
                            checkpoint(report, args.output, phase + ":request", request=observation)

            deadline = time.monotonic() + 10
            progress("http:readiness")
            while True:
                if service.poll() is not None:
                    raise RuntimeError(f"HTTP service exited: {logs.read_text(encoding='utf-8')[-4000:]}")
                try:
                    if request("/health") == "ready":
                        break
                except OSError:
                    pass
                if time.monotonic() >= deadline:
                    raise RuntimeError("HTTP readiness deadline exceeded")
                time.sleep(0.02)
            expected = {"text": "中文🙂 ' \\", "number": "42", "absent": True, "rows": 1, "cols": 3}
            progress("http:acceptance")
            if args.performance_seconds:
                before = process_sample(service.pid)
                began = time.monotonic()
                deadline = began + args.performance_seconds
                def measure(_):
                    buckets = [0]*10001
                    successes = 0
                    errors = {}
                    examples = []
                    connection = http.client.HTTPConnection("127.0.0.1", http_port, timeout=4)
                    while time.monotonic() < deadline:
                        entered = time.monotonic()
                        category = "success"
                        observed_body = None
                        try:
                            observed_body = request("/read", persistent=connection)
                            if observed_body.startswith("error:"):
                                category = "ku_error:" + observed_body[6:70]
                            elif json.loads(observed_body) != expected:
                                category = "wrong_fields"
                        except Exception as error:
                            # Count the failed logical request once. Closing
                            # permits a subsequent new request to reconnect;
                            # this request is never replayed.
                            connection.close()
                            category = type(error).__name__
                            if len(examples) < 2:
                                examples.append({"category": category, "message": str(error)[:200],
                                                 "body": observed_body[:200] if observed_body is not None else None})
                        if category != "success" and len(examples) < 2 and not any(item.get("body") == observed_body for item in examples):
                            examples.append({"category": category, "body": observed_body[:200] if observed_body is not None else None})
                        buckets[min(10000, int((time.monotonic()-entered)*10000))] += 1
                        if category == "success":
                            successes += 1
                        else:
                            errors[category] = errors.get(category, 0)+1
                    connection.close()
                    return buckets, successes, errors, examples
                with concurrent.futures.ThreadPoolExecutor(max_workers=8) as clients:
                    rows = list(clients.map(measure, range(8)))
                elapsed = time.monotonic()-began
                histogram = [sum(row[0][index] for row in rows) for index in range(10001)]
                completed = sum(histogram)
                def percentile(fraction):
                    target, count = max(1, int(completed*fraction+.999999)), 0
                    for index, bucket in enumerate(histogram):
                        count += bucket
                        if count >= target:
                            return (index+1)/10
                    return 0
                failures = {}
                for row in rows:
                    for key, count in row[2].items():
                        failures[key] = failures.get(key, 0)+count
                report["throughput"] = {"seconds": elapsed, "clients": 8,
                    "arrivals_completed": completed, "successes": sum(row[1] for row in rows),
                    "errors": failures, "requests_per_second": completed/elapsed,
                    "error_examples": [example for row in rows for example in row[3]][:12],
                    "p50_ms": percentile(.5), "p95_ms": percentile(.95), "p99_ms": percentile(.99),
                    "before": before, "after": process_sample(service.pid),
                    "scope": "HTTP read -> Ku four-connection libpq client -> private PostgreSQL directly -> per-field JSON validation; no Python fault proxy; same-host fixed eight persistent HTTP clients; no failed-request replay or write faults"}
                assert completed > 0 and not failures, report["throughput"]
            else:
                progress("http:parameters-fields-unicode-null")
                assert json.loads(request("/read")) == expected
                report["checks"]["parameters_fields_unicode_null"] = "passed"
                if getattr(args, 'installed_contracts', False):
                    typed = json.loads(request('/typed-owned'))
                    assert typed == {'integer': 17, 'enabled': True, 'text': expected['text'],
                                     'absent': True, 'ordinary': expected['text'], 'after': '9'}, typed
                    report['checks']['typed_parameters_unicode_null_and_detached_results'] = 'passed'
                progress("http:write-normal")
                assert request("/insert/normal") == "中文🙂 payload"
                if os.name == "nt":
                    # Retain the previous oracle's literal bytes as evidence;
                    # correctness below is checked independently of this argv.
                    report["psql_unicode_argv_literal_utf8_hex"] = sql(
                        "SELECT encode(convert_to('中文🙂 payload', 'UTF8'), 'hex')")
                # ASCII SQL and output avoid depending on Windows psql's
                # non-ASCII argv conversion while checking the actual DB bytes.
                write_observation = json.loads(sql(
                    "SELECT json_build_object("
                    "'server_encoding', current_setting('server_encoding'), "
                    "'client_encoding', current_setting('client_encoding'), "
                    "'total_count', (SELECT count(*) FROM ku_events), "
                    "'rows', (SELECT COALESCE(json_agg(json_build_object("
                    "'id_utf8_hex', encode(convert_to(id, 'UTF8'), 'hex'), "
                    "'payload_utf8_hex', encode(convert_to(payload, 'UTF8'), 'hex'), "
                    "'octet_length', octet_length(convert_to(payload, 'UTF8')))), '[]'::json) "
                    "FROM (SELECT id, payload FROM ku_events ORDER BY id LIMIT 2) AS observed))"))
                report["write_observation"] = write_observation
                progress("http:write-observation")
                payload_bytes = "中文🙂 payload".encode("utf-8")
                assert write_observation["total_count"] == 1, write_observation
                assert write_observation["rows"] == [{
                    "id_utf8_hex": b"normal".hex(), "payload_utf8_hex": payload_bytes.hex(),
                    "octet_length": len(payload_bytes)}], write_observation
                report["checks"]["write_side_effect"] = "exactly one row"
                progress("http:large-result")
                assert request("/rows") == "10000:10000"
                report["checks"]["large_result"] = "10000 rows, 2 columns, last row verified"
                progress("fault:slow-query")
                slow = request("/slow")
                slow_request = dict(report["last_request"])
                assert slow == "error:execution_unknown", slow
                progress("fault:timeout-new-read")
                recover_fault_reads(request, report, expected, "timeout_recovery", slow_request,
                                    start_event="original /slow response finished; subsequent checkpoints consume this window",
                                    progress=lambda index: progress("fault:timeout-new-read", new_request=index))
                report["checks"]["timeout_and_new_request_recovery"] = slow
                progress("fault:acknowledgement-lost-write")
                proxy.drop_insert.set()
                unknown = request("/insert/lost")
                lost_write_request = dict(report["last_request"])
                assert proxy.dropped.wait(1) and unknown == "error:execution_unknown", unknown
                progress("fault:acknowledgement-lost-side-effect")
                count = sql("SELECT count(*) FROM ku_events WHERE id='lost'")
                assert count == "1", count
                progress("fault:acknowledgement-lost-new-read")
                recover_fault_reads(request, report, expected, "lost_write_recovery", lost_write_request,
                                    start_event="original /insert/lost response finished; proxy confirmation, exactly-one-row oracle and checkpoints consume this window",
                                    progress=lambda index: progress("fault:acknowledgement-lost-new-read", new_request=index))
                report["checks"]["commit_acknowledgement_lost"] = {"reported": unknown, "actual_rows": int(count), "replayed": False}
                progress("fault:disconnect-terminate-backend")
                terminated = sql("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE application_name='ku_runtime_acceptance'")
                report["disconnect_backend_termination"] = {
                    "attempted": len(terminated.splitlines()),
                    "reported_terminated": terminated.splitlines().count("t"),
                    "raw_result": terminated[:256]}
                # Acquire retires stale slots lazily and a replacement connect
                # shares the original acquire deadline. No contract promises
                # that the second request succeeds. These are distinct read-only
                # requests; no failed operation or write is replayed.
                began = time.monotonic()
                recovery = {}
                report["disconnect_recovery"] = recovery
                recover_new_reads(request, lambda: report["last_request"], expected, recovery,
                                  began=began,
                                  deadline_seconds=report["parameters"]["fault_recovery_deadline_seconds"],
                                  max_new_reads=report["parameters"]["disconnect_recovery_max_new_reads"],
                                  intermediate_errors=report["parameters"]["disconnect_recovery_intermediate_errors"],
                                  start_event="pg_terminate_backend returned and termination result recorded",
                                  progress=lambda index: progress("fault:disconnect-new-read", new_request=index))
                report["checks"]["database_disconnect_recovery"] = {
                    "first": recovery["observations"][0]["body_prefix"], "next": "passed",
                    "new_read_requests": len(recovery["observations"]), "failed_request_replay": False}
                progress("fault:bounded-dependency-pressure")
                with concurrent.futures.ThreadPoolExecutor(max_workers=12) as pool:
                    outcomes = list(pool.map(lambda _: request("/slow"), range(12)))
                began = time.monotonic()
                counts = {value: outcomes.count(value) for value in sorted(set(outcomes))}
                assert all(value.startswith("error:") for value in outcomes), counts
                recovery = {}
                report["pressure_recovery"] = recovery
                recover_new_reads(request, lambda: report["last_request"], expected, recovery,
                                  began=began,
                                  deadline_seconds=report["parameters"]["fault_recovery_deadline_seconds"],
                                  max_new_reads=report["parameters"]["disconnect_recovery_max_new_reads"],
                                  intermediate_errors=report["parameters"]["disconnect_recovery_intermediate_errors"],
                                  start_event="all 12 pressure requests completed and the client pool joined",
                                  progress=lambda index: progress("fault:bounded-dependency-pressure-new-read", new_request=index))
                report["checks"]["bounded_dependency_pressure_recovery"] = counts
            progress("http:connection-accounting")
            pressure = report.get("pressure_recovery")
            connections = check_connection_retirement(
                "pressure_connection_retirement", "database_connections_after_dependency_pressure",
                "database_connection_overflow_activity", 4,
                pressure["started_monotonic"] if pressure else time.monotonic(),
                pressure["absolute_deadline_monotonic"] if pressure else None,
                report["parameters"]["session_retirement_max_observations"] if pressure else 1)
            report["database_connections_before_exit"] = connections
            progress("http:runtime-metrics")
            report["runtime_metrics"] = json.loads(request("/__ku/metrics", control=True))
            assert len(report["runtime_metrics"]["loops"]) == args.loops
            assert all(loop["requests"] for loop in report["runtime_metrics"]["loops"])
            database_metrics = report["runtime_metrics"]["database"]
            validate_database_metrics(database_metrics, lane, not args.performance_seconds)
            if not args.performance_seconds:
                if lane == "sync":
                    report["checks"]["cancel_confirmed_and_local_charge_retired"] = database_metrics["confirmed_cancellations"]
                else:
                    # The async pump evicts/shuts down a failed lease; it does
                    # not execute synchronous PQcancel + drain confirmation.
                    report["checks"]["unknown_outcome_and_local_charge_retired"] = {
                        "unknown_results": database_metrics["unknown_results"],
                        "confirmed_cancellations": database_metrics["confirmed_cancellations"],
                        "database_rollback_confirmed": False,
                        "failed_request_replay": False}
            progress("http:normal-drain")
            drain_began = time.monotonic()
            drain_deadline = drain_began + report["parameters"]["fault_recovery_deadline_seconds"]
            report["normal_drain"] = {"started_monotonic": drain_began,
                                      "absolute_deadline_monotonic": drain_deadline,
                                      "start_event": "original drain request begins; request, checkpoints, process wait and session observations share this window"}
            request("/__ku/drain", method="POST", control=True, deadline=drain_deadline)
            wait_service_exit(service, drain_deadline)
            assert service.returncode == 0, service.returncode
            report["checks"]["normal_drain_exit"] = service.returncode
            if getattr(args, 'installed_contracts', False):
                if 'installed-pg-contract-ok' not in logs.read_text(encoding='utf-8', errors='replace'):
                    raise RuntimeError('strict-reset/owned-after-close startup contract did not complete')
                report['checks']['strict_reset_same_backend_and_owned_after_close'] = 'passed'
            progress("http:connections-after-exit")
            check_connection_retirement(
                "drain_connection_retirement", "database_connections_after_exit",
                "database_connections_after_exit_activity", 0, drain_began, drain_deadline,
                report["parameters"]["session_retirement_max_observations"])
            report["checks"]["database_connections_after_exit"] = 0
            report["status"] = "checks_passed"
        except Exception as error:
            report["status"] = "failed"
            failure = f"{type(error).__name__}: {error}"
            if control_token:
                failure = failure.replace(control_token, "<control-token>")
            report["failure"] = failure[:2048]
            report["failure_phase"] = report.get("acceptance_phase", report.get("current_phase", "unknown"))
            report["failure_request"] = dict(report.get("last_request", {}))
            report["failure_trace"] = [
                {"file": Path(frame.filename).name[:128], "line": frame.lineno,
                 "function": frame.name[:128]}
                for frame in traceback.extract_tb(error.__traceback__, limit=-12)]
            # JSONDecodeError alone hides valid HTTP error bodies such as
            # error:acquire_timeout. Print and persist the original response
            # before a distinct control request can replace last_request.
            checkpoint(report, args.output, "diagnostic:failure", failure=report["failure"],
                       failure_phase=report["failure_phase"], request=report["failure_request"])
            if request is not None and service is not None and service.poll() is None:
                try:
                    report["failure_runtime_metrics"] = json.loads(request(
                        "/__ku/metrics", control=True, phase="diagnostic:failure-metrics"))
                except Exception as metrics_error:
                    report["failure_runtime_metrics_error"] = (
                        f"{type(metrics_error).__name__}: {metrics_error}"
                        .replace(control_token, "<control-token>"))[:2048]
            if logs.is_file():
                with logs.open("rb") as stream:
                    stream.seek(max(0, stream.seek(0, os.SEEK_END) - 8192))
                    tail = stream.read(8192).decode("utf-8", errors="replace")
                report["service_log_tail"] = tail.replace(control_token, "<control-token>") if control_token else tail
            raise
        finally:
            cleanup_fixture(report, args.output, service, proxy, data,
                (None if external_owner else lambda: execute([tools / "pg_ctl", "-D", data, "-w", "-t", "15", "stop", "-m", "immediate"], env=tool_environment)), started,
                on_checkpoint=on_checkpoint)
    report["status"] = "passed"
    progress("fixture:finished")
    return report


def validate_database_metrics(metrics, lane, with_faults):
    assert metrics["reserved_connections"] == 4, metrics
    assert metrics["reserved_waiters"] == 8, metrics
    assert metrics["pending_operations"] == 0, metrics
    assert metrics["pending_bytes"] == 0, metrics
    assert metrics["pg_client_metrics_valid"] is True, metrics
    assert metrics["pg_client_active_slots"] == 0, metrics
    assert metrics["pg_client_waiters"] == 0, metrics
    assert 1 <= metrics["pg_client_peak_active_slots"] <= 4, metrics
    assert 0 <= metrics["pg_client_peak_waiters"] <= 8, metrics
    if with_faults:
        assert metrics["pg_client_acquire_timeouts"] > 0, metrics
        assert metrics["pg_client_discarded_connections"] > 0, metrics
        assert 0 < metrics["pg_client_broken_discards"] <= metrics["pg_client_discarded_connections"], metrics
        if lane == "sync":
            assert metrics["confirmed_cancellations"] > 0, metrics
        else:
            assert metrics["unknown_results"] > 0, metrics


def run_lanes(args):
    lanes = getattr(args, "lanes", None) or (["sync", "async"] if args.lane == "both" else [args.lane])
    output = args.output.resolve()
    report = {"status": "running", "required_lanes": lanes, "lanes": {},
              "database_retry": False,
              "execution_policy": "sequential independent private clusters; no failed-request replay",
              "throughput_policy": "independent per-lane measurements; never pool lane QPS",
              "outer_acceptance_deadline": "unchanged; controlled by the existing CI process owner"}
    checkpoint(report, output, "lanes:starting")
    blocked = None
    interruption = None
    for lane in lanes:
        raw_output = output.with_name(f"{output.stem}.{lane}{output.suffix or '.json'}")
        entry = {"status": "blocked" if blocked else "running", "report_file": str(raw_output)}
        report["lanes"][lane] = entry
        if blocked:
            entry["reason"] = blocked
            checkpoint(report, output, "lane:blocked", lane=lane)
            continue

        def mirror(raw):
            # Existing phase boundaries only. In particular no disk writes are
            # added to the separate read-throughput request loop.
            entry["report"] = raw
            checkpoint(report, output, "lane:checkpoint", lane=lane,
                       lane_phase=raw.get("current_phase"))

        lane_args = argparse.Namespace(**(vars(args) | {"output": raw_output}))
        # Replace any earlier invocation's raw output before preflight. An old
        # successful cleanup receipt must never authorize the next new lane.
        checkpoint({"lane": lane, "status": "running"}, raw_output, "lane:starting")
        error = None
        try:
            run_lane(lane_args, lane, mirror)
        except BaseException as failure:
            error = failure
            if getattr(failure, "fixture_tool_tree_cleanup", None) is ToolTreeCleanup.UNCONFIRMED:
                entry["tool_tree_cleanup_confirmed"] = False
            if not isinstance(failure, Exception):
                interruption = failure
        finally:
            # Cleanup writes directly to the independent raw report even when
            # an earlier check raises; always retain that final cleanup result.
            if raw_output.is_file():
                try:
                    with raw_output.open("rb") as stream:
                        raw_bytes = stream.read(1048577)
                    if len(raw_bytes) > 1048576:
                        raise ValueError("lane report exceeds its 1 MiB evidence limit")
                    entry["report_sha256"] = hashlib.sha256(raw_bytes).hexdigest()
                    entry["report"] = json.loads(raw_bytes)
                except (OSError, ValueError) as failure:
                    entry["report_read_error"] = f"{type(failure).__name__}: {failure}"[:2048]
                    error = error or failure
                    blocked = f"{lane} lane final report is unavailable; cleanup is not confirmed"
            raw = entry.get("report", {})
            cleanup_confirmed = raw.get("cleanup_errors") == []
            entry["status"] = ("passed" if error is None and raw.get("status") == "passed"
                               and cleanup_confirmed else "failed")
            if error is not None:
                entry["failure"] = f"{type(error).__name__}: {error}"[:2048]
                if raw.get("status") != "failed" and "report_read_error" not in entry:
                    raw["status"] = "failed"
                    raw["failure"] = entry["failure"]
                    checkpoint(raw, raw_output, "lane:failed")
                    entry["report_sha256"] = hashlib.sha256(raw_output.read_bytes()).hexdigest()
            if not cleanup_confirmed:
                blocked = f"{lane} lane cleanup is not confirmed; no further fixture may start"
            if (entry.get("tool_tree_cleanup_confirmed") is False
                    or raw.get("tool_tree_cleanup_confirmed") is False):
                entry["tool_tree_cleanup_confirmed"] = False
                blocked = f"{lane} lane tool process tree cleanup is unconfirmed; the outer owner must reclaim it before another fixture may start"
            if interruption is not None:
                blocked = f"{lane} lane interrupted; no further fixture may start"
            if entry["status"] != "passed":
                report["status"] = "failed"
            checkpoint(report, output, "lane:finished", lane=lane, status=entry["status"])

    report["status"] = "passed" if all(entry["status"] == "passed" for entry in report["lanes"].values()) else "failed"
    checkpoint(report, output, "lanes:finished")
    if interruption is not None:
        raise interruption
    if report["status"] != "passed":
        raise RuntimeError(f"HTTP PostgreSQL lifecycle failed; independent reports: {output}")
    return report


def main():
    report = run_lanes(parse_args())
    print(json.dumps({"status": report["status"], "lanes": {
        lane: entry["status"] for lane, entry in report["lanes"].items()}}, ensure_ascii=False))


if __name__ == "__main__":
    # pg_ctl starts postgres outside the invoking process group. Let SIGTERM
    # unwind the same fixture cleanup that handles a keyboard interruption.
    if os.name == "posix":
        signal.signal(signal.SIGTERM, signal.default_int_handler)
    main()
