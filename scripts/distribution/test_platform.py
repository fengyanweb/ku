"""Offline platform contract tests. Never launch a toolchain or PostgreSQL."""
from contextlib import ExitStack, contextmanager, redirect_stdout
import io
import os
from pathlib import Path
import runpy
import sys
import tempfile
import unittest
from unittest.mock import Mock, create_autospec, patch

HERE = Path(__file__).resolve().parent
BUILD = runpy.run_path(str(HERE / "build.py"))
VERIFY = runpy.run_path(str(HERE / "verify.py"))
PG = runpy.run_path(str(HERE / "pg.py"))
PACK = PG["pack"]
LIFECYCLE = PACK["REPO"] / "tests/acceptance/http_pg_lifecycle.py"
GNU = "x86_64-pc-windows-gnu"
MSVC = "x86_64-pc-windows-msvc"
LINUX = "x86_64-unknown-linux-gnu"


class WindowsImports(unittest.TestCase):
    def test_objdump_from_unicode_installation(self):
        path = Path("Ku 中文 目录") / "安装 路径" / "ku.exe"
        with patch.object(VERIFY["subprocess"], "check_output", return_value=b"DLL Name: KERNEL32.dll\r\n") as call:
            self.assertEqual(VERIFY["windows_imports"](GNU, path, {}), ["kernel32.dll"])
            call.assert_called_once_with(["objdump", "-p", "ku.exe"], cwd=path.parent, env={}, timeout=30)

    def test_dumpbin_non_utf8_path_and_release_libraries(self):
        raw = (b"Dump of file C:\\Ku\\\xd6\xd0\xce\xc4.exe\r\n"
               b"  KERNEL32.dll\r\n  MSVCP140_ATOMIC_WAIT.dll\r\n  kernel32.DLL\r\n"
               b"  VCRUNTIME140_1.dll\r\n  api-ms-win-crt-heap-l1-1-0.dll\r\n")
        self.assertEqual(VERIFY["imports"](MSVC, raw), [
            "api-ms-win-crt-heap-l1-1-0.dll", "kernel32.dll",
            "msvcp140_atomic_wait.dll", "vcruntime140_1.dll",
        ])

    def test_gnu_runtime_only_in_gnu_output(self):
        for lib in (b"libgcc_s_seh-1.dll", b"libwinpthread-1.dll", b"libstdc++-6.dll"):
            with self.subTest(lib=lib):
                raw = b"\tDLL Name: " + lib + b"\r\n"
                self.assertEqual(VERIFY["imports"](GNU, raw), [lib.decode()])
                with self.assertRaisesRegex(ValueError, "GNU runtime"):
                    VERIFY["imports"](MSVC, b" KERNEL32.dll\n  " + lib + b"\n")

    def test_reject_unknown_import_output(self):
        for target in (GNU, MSVC):
            with self.subTest(target=target), self.assertRaisesRegex(ValueError, "import table"):
                VERIFY["imports"](target, b"file.exe: file format pei-x86-64\n")

    def test_reject_debug_crt(self):
        for target, prefix in ((MSVC, b"  "), (GNU, b"\tDLL Name: ")):
            for dll in (b"ucrtbased.dll", b"MSVCP140D.dll", b"VCRUNTIME140_1D.dll",
                        b"MSVCR120D.dll", b"MSVCP140D_ATOMIC_WAIT.dll"):
                with self.subTest(target=target, dll=dll), self.assertRaisesRegex(ValueError, "debug CRT"):
                    VERIFY["imports"](target, prefix + b"KERNEL32.dll\n" + prefix + dll + b"\r\n")


class CompilerPin(unittest.TestCase):
    def test_tooling_checkout_cannot_mask_source_changes(self):
        pin = "5" * 40
        source = Path("private compiler")
        for responses, hashes, error in [
            (["6" * 40], [], "pinned checkout"),
            ([pin, " M src/lib.rs"], [], "pinned checkout"),
            ([pin, "", " M scripts/distribution/build.py"], [], "clean tools"),
            ([pin, "", "", "crates/file.rs"], [], "inputs differ"),
            ([pin, "", "", ""], ["a", "b"], "inputs differ"),
            ([pin, "", "", ""], ["a", "a"], None)
        ]:
            with self.subTest(responses=responses, hashes=hashes), ExitStack() as stack:
                fn = BUILD["check_source"]
                stack.enter_context(patch.dict(fn.__globals__, text=Mock(side_effect=responses)))
                stack.enter_context(patch.dict(BUILD["pack"]["bundle"], source_digest=Mock(side_effect=hashes)))
                if error:
                    stack.enter_context(self.assertRaisesRegex(ValueError, error))
                fn(source, pin)


class NativeHosts(unittest.TestCase):
    def test_glibc_required_versions(self):
        VERIFY["check_glibc"]("Name: GLIBC_2.9  Name: GLIBC_2.31  Name: GLIBC_2.2.5")
        for versions in ("GLIBC_2.32 GLIBC_2.31", "GLIBC_3.0", "", "GLIBCXX_3.4.28"):
            with self.subTest(versions=versions), self.assertRaisesRegex(ValueError, "glibc"):
                VERIFY["check_glibc"](versions)

    def test_linux_build_baseline_and_validation_hosts(self):
        with patch("platform.system", return_value="Linux"), patch("platform.machine", return_value="x86_64"), \
                patch("os.confstr", create=True) as libc:
            libc.return_value = "glibc 2.31"
            BUILD["host"](LINUX)
            libc.assert_called_with("CS_GNU_LIBC_VERSION")
            libc.return_value = "glibc 2.39"
            BUILD["host"](LINUX, packaging=False)
            with self.assertRaisesRegex(ValueError, "Bullseye"):
                BUILD["host"](LINUX)
            for invalid in (None, "musl 1.2", ""):
                libc.return_value = invalid
                with self.subTest(libc=invalid), self.assertRaises(ValueError):
                    BUILD["host"](LINUX, packaging=False)

    @contextmanager
    def windows(self):
        tools = {name: "C:/tools/" + name for name in
                 ("gcc.exe", "g++.exe", "ninja", "cmake", "clang.exe", "cl", "link", "dumpbin")}
        triples = {exe: "x86_64-w64-mingw32" for exe in ("gcc.exe", "g++.exe")}
        triples["clang.exe"] = "x86_64-pc-windows-msvc"
        env = {"VSCMD_ARG_TGT_ARCH": "x64", "WindowsSdkDir": "C:/SDK"}

        def compiler(exe, flag):
            self.assertEqual(flag, "-dumpmachine")
            return triples[Path(exe).name]

        with patch.dict(os.environ, env, clear=True), patch("platform.system", return_value="Windows"), \
                patch("platform.machine", return_value="AMD64"), patch("shutil.which", side_effect=tools.get), \
                patch.dict(BUILD["host"].__globals__, text=compiler):
            yield tools, triples

    def test_spaces_are_quoted_only_for_the_command_parser(self):
        for triple, key in ((MSVC, "clang.exe"), (GNU, "gcc.exe")):
            with self.subTest(target=triple), self.windows() as (tools, _):
                for tool in ("clang.exe", "gcc.exe", "g++.exe"):
                    tools[tool] = "C:/Program Files/Kit/bin/" + tool
                BUILD["host"](triple)
                self.assertEqual(os.environ["KU_CC"], '"' + tools[key] + '"')
                self.assertEqual(os.environ["KU_INTEROP_CC"], tools[key])
                self.assertEqual(os.environ["KU_INTEROP_GO_CC"], tools["gcc.exe"])

    def test_gnu_compiler_pair_and_build_tools(self):
        with self.windows() as (tools, triples):
            BUILD["host"](GNU)
            self.assertEqual(os.environ["KU_CC"], tools["gcc.exe"])
            self.assertEqual(os.environ["KU_INTEROP_CXX"], tools["g++.exe"])
            for missing in ("ninja", "cmake"):
                with self.subTest(missing=missing), patch.dict(tools, {missing: None}):
                    BUILD["host"](GNU, packaging=False)
                    with self.assertRaises(ValueError):
                        BUILD["host"](GNU)
            with patch.dict(tools, {"g++.exe": "C:/other/g++.exe"}), self.assertRaises(ValueError):
                BUILD["host"](GNU)
            triples["g++.exe"] = "i686-w64-mingw32"
            with self.assertRaises(ValueError):
                BUILD["host"](GNU)

    def test_msvc_requires_matching_target_and_tools(self):
        with self.windows() as (tools, triples):
            BUILD["host"](MSVC)
            self.assertEqual(os.environ["KU_CC"], tools["clang.exe"])
            self.assertEqual(os.environ["KU_INTEROP_GO_CC"], tools["gcc.exe"])
            for missing in ("cl", "link", "dumpbin"):
                with self.subTest(missing=missing), patch.dict(tools, {missing: None}), self.assertRaises(ValueError):
                    BUILD["host"](MSVC)
            for key, value in (("WindowsSdkDir", ""), ("VSCMD_ARG_TGT_ARCH", "x86")):
                with self.subTest(key=key), patch.dict(os.environ, {key: value}), self.assertRaises(ValueError):
                    BUILD["host"](MSVC)
            for triple in ("aarch64-pc-windows-msvc", "x86_64-w64-mingw32"):
                triples["clang.exe"] = triple
                with self.subTest(triple=triple), self.assertRaises(ValueError):
                    BUILD["host"](MSVC)


class WindowsProviders(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name)
        self.provider = self.work / "PG 17"
        for name in ("pg_config.exe", "initdb.exe", "pg_ctl.exe", "psql.exe", "postgres.exe", "libpq.dll"):
            (self.provider / "bin").mkdir(parents=True, exist_ok=True)
            (self.provider / "bin" / name).touch()
        (self.provider / "lib").mkdir()
        (self.provider / "lib/libpq.lib").write_bytes(b"fixture")

    def test_msvc_never_inherits_gnu_manifest(self):
        env = {"KU_PG_PRIVATE_MANIFEST": "old"}
        PG["windows_provider"](MSVC, self.provider, None, self.work, env)
        self.assertNotIn("KU_PG_PRIVATE_MANIFEST", env)
        self.assertEqual(Path(env["KU_PG_RUNTIME_DIR"]), self.provider.resolve() / "bin")
        self.assertEqual((self.work / "link/libpq.lib").read_bytes(), b"fixture")
        self.assertFalse((self.work / "link/libpq.dll.a").exists())

    def test_gnu_requires_pinned_helpers_and_complete_outputs(self):
        for name in PG["builder"]["pg_helpers"]:
            (self.work / name).write_bytes(b"fixture")
        stage = Path("stage")
        with patch("subprocess.run") as command, patch.dict(os.environ, KU_INTEROP_GO_CC="gcc.exe"):
            with self.assertRaisesRegex(ValueError, "PG helper mismatch"):
                PG["windows_provider"](GNU, self.provider, self.work, stage, {})
            command.assert_not_called()
            with patch.dict(PG["pack"], digest=lambda f: PG["builder"]["pg_helpers"][f.name]), \
                    patch.object(Path, "is_file", autospec=True, side_effect=lambda p: self.provider.resolve() in p.parents):
                with self.assertRaisesRegex(ValueError, "missing private MinGW PG files"):
                    PG["windows_provider"](GNU, self.provider, self.work, stage, {})
            self.assertIn("gcc.exe", command.call_args.args[0])
            self.assertFalse((self.work / "link").exists())


class PostgresEntrypoint(unittest.TestCase):
    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        self.base = Path(stack.enter_context(tempfile.TemporaryDirectory())).resolve()
        self.root = self.base / "Ku 安装"
        self.root.mkdir()
        self.ku = self.root / "ku.exe"
        self.ku.write_bytes(b"not an executable")
        self.receipt = self.base / "manifest.json"
        self.output = self.base / "results"
        self.sdk = dict(bundle_id="unit-sdk", cli={"path": self.ku.name},
                        rustc={"toolchain": "1.99.1-" + GNU})
        PACK["write"](self.receipt, dict(target=GNU, version="1.2.3", source_commit="a" * 40,
                                        files=PACK["files"](self.root), bundle_id=self.sdk["bundle_id"]))
        self.sdk_check = create_autospec(PACK["bundle"]["verify"], return_value=self.sdk)
        stack.enter_context(patch.dict(PACK["bundle"], verify=self.sdk_check))
        stack.enter_context(patch.dict(PG["builder"], host=create_autospec(BUILD["host"])))
        env = {"PGHOST": "unused", "PGSERVICE": "unused", "DATABASE_URL": "unused", "KU_SDK": "unused",
               "KU_CC": "gcc", "KU_PG_LIB": "private", "KU_PG_PRIVATE_MANIFEST": "private/manifest.json",
               "KU_PG_TOOL_DIR": "tools", "KU_PG_RUNTIME_DIR": "private/runtime"}
        stack.enter_context(patch.dict(os.environ, env))
        with patch.object(sys, "path", [str(LIFECYCLE.parent), *sys.path]):
            self.fixture = runpy.run_path(str(LIFECYCLE))
        self.seen = {}
        stack.enter_context(patch.dict(self.fixture["run_lanes"].__globals__, run_lane=self.fake_lane))
        self.launch = stack.enter_context(patch("subprocess.run", side_effect=self.command))
        stack.enter_context(patch("subprocess.Popen", side_effect=AssertionError("unexpected external process")))
        self.remove_lane = False

    def fake_lane(self, args, lane, on_checkpoint):
        # Exercise the actual parser and report writer, with no service or database.
        sample = PG["fixture"](lane)
        self.fixture["checkpoint"]({"status": "passed", "lane": lane, "cleanup_errors": [],
                                    "fixture": sample.name, "fixture_sha256": PACK["digest"](sample),
                                    "cli_sha256": PACK["digest"](args.ku)}, args.output, "unit-test")

    def command(self, argv, *, cwd, env, check, timeout):
        self.assertEqual(argv[:3], [sys.executable, "-B", LIFECYCLE])
        self.assertEqual(cwd, self.output)
        self.assertTrue(check)
        self.assertGreater(timeout, 0)
        self.assertFalse({"PGHOST", "PGSERVICE", "DATABASE_URL", "KU_SDK"}.intersection(env))
        for key in ("KU_CC", "KU_PG_LIB", "KU_PG_PRIVATE_MANIFEST", "KU_PG_TOOL_DIR", "KU_PG_RUNTIME_DIR"):
            self.assertEqual(env[key], os.environ[key])
        self.assertEqual(env["RUSTUP_TOOLCHAIN"], self.sdk["rustc"]["toolchain"])
        self.assertEqual(env["CARGO_NET_OFFLINE"], "true")
        args = self.fixture["parse_args"](list(map(str, argv[3:])))
        self.assertEqual(args.ku, self.ku)
        self.assertEqual(args.output.parent, self.output)
        self.assertEqual(args.profile, "release")
        self.assertFalse(args.performance_seconds)
        self.assertIsNone(args.database_owner_config)
        key = args.output.stem
        self.assertNotIn(key, self.seen)
        self.assertEqual(args.installed_contracts, key == "reset")
        self.assertEqual(args.tasks_async, key == "tasks")
        with redirect_stdout(io.StringIO()):
            report = self.fixture["run_lanes"](args)
        self.seen[key] = report["required_lanes"]
        if self.remove_lane and key == "tasks":
            del report["lanes"]["tasks-run"]
            PACK["write"](args.output, report)

    def test_flags_match_fixture_and_all_lanes(self):
        PG["verify"](self.root, self.receipt, self.output)
        self.sdk_check.assert_called_once_with(self.root, "1.2.3", "a" * 40, GNU)
        self.assertEqual(self.seen, {
            "async": ["async-example"], "wait": ["pool-wait"], "typed": ["typed"],
            "reset": ["sync", "async"], "tasks": ["tasks-native", "tasks-runner", "tasks-run"],
        })

    def test_long_pg_socket_name_uses_short_private_fixture_parent(self):
        with patch("tempfile.gettempdir", return_value="/" + "临" * 22):
            PG["verify"](self.root, self.receipt, self.output)
        if os.name == "posix":
            for call in self.launch.call_args_list:
                self.assertEqual(call.kwargs["env"]["TMPDIR"], "/tmp")

    def test_incomplete_lane_evidence_rejected(self):
        self.remove_lane = True
        with self.assertRaisesRegex(ValueError, "tasks"):
            PG["verify"](self.root, self.receipt, self.output)

    def test_contract_fixtures_and_corrupted_evidence(self):
        self.assertEqual(PACK["digest"](PG["fixture"]("sync")),
                         "01c7ba5cf3fe0e70f52f8a95c785a0ea0bc6af2a0b4134381b75c748850a92c9")
        self.assertEqual(PACK["digest"](PG["fixture"]("async")),
                         "f0a94e520dd5f61844421d548ad86ac6962805f96a45751055a391dc50fa2a58")
        PG["verify"](self.root, self.receipt, self.output)
        (self.output / "reset.async.json").write_text("{}")
        with self.assertRaisesRegex(ValueError, "invalid PG receipt"):
            PG["check_reports"](self.output / "reset.json", {"sync", "async"}, PACK["digest"](self.ku))

    def test_mismatched_install_never_launches(self):
        self.ku.write_bytes(b"different")
        with self.assertRaisesRegex(ValueError, "installed files"):
            PG["verify"](self.root, self.receipt, self.output)
        self.launch.assert_not_called()
        self.assertFalse(self.output.exists())


if __name__ == "__main__":
    unittest.main()
