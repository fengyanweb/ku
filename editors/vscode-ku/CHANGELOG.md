# Changelog

## 0.0.22

- Keep signature help and hover available when calling a function after `await`.
- Inspect inferred types for generic calls and typed array callbacks. String methods are suggested on HTTP query values accessed with a variable key.
- Get signatures for math functions, string joins, numeric conversions, file metadata, process variables, command-line arguments and safe output. Available APIs depend on your selected Ku CLI and SDK.
- Complete local module paths and navigate imported declarations from the project's source root. Saving a module refreshes diagnostics for open, saved files that directly import it.
- Find references to a local variable or parameter and rename it within the current file when the edit is unambiguous.
- Apply a Quick Fix for a suggested field spelling, a missing standard module import or an unsupported keyword.

## 0.0.21 — Ku 0.0.21 integration

- Select the Ku CLI for the workspace and inspect its executable, compiler version and build identity with **Ku: Show Version**.
- Check a saved file to see compiler spelling suggestions in Problems. Run a file in the integrated terminal to use the 0.0.21 CLI’s interactive input.
- Install the offline file named `ku-language-0.0.21.vsix`. Ku’s CLI, SDK and optional library toolchains are installed separately.

## 0.0.21 — KU-DX-01 local build (2026-11-24)

- Display optional compiler related locations in Problems, including ownership transfer and expected-parameter declarations; preserve older CLI JSON compatibility.
- Invalidate contributions when a related source changes and retain distinct diagnostic contexts. Existing check timing/settings and manual queue behavior remain unchanged.
- Show the resolved executable and full source/build identities on explicit Show Version; tolerate older CLIs without that interface.
- Explain full date/time input for `time.parse` with a compiled UTC-midnight example. Existing nullable/Task/destructuring field assistance was verified and retained.
- Align the task-deadline workflow with the independent `examples/dx-tasks` project.


## 0.0.21 — current language and daily-editor delivery (2026-11-22)

- Scope-aware local/member completion, function signatures, struct/object returns, Task/Result unwrapping, nested destructuring and optional fields; conservative unknown types.
- Real locked-package imports, readable source/binding definitions and explicit CLI-managed dependency installation.
- Audited time/Duration, array, HTTP, PG and compression signatures; structured async highlighting and runnable snippets.
- CLI picker, actual path/version display, interactive Run, project-aware cwd and build output selection; preserve existing IDs/settings.
- Static editing in Restricted Mode, bounded/redacted tool logs and owned-process cancellation.
- Retain the prior diagnostic-queue repair and add isolated installed-VSIX/real CLI validation; update English/Chinese docs and add plugin-only three-platform CI definition.
- Extension version is independent of the tested Ku 0.0.20 daily SDK; do not equate same-version release bundles with daily SDK capabilities.

# 0.0.20

- 修复 CLI 查找、检查进程和文档失效时的诊断队列处理。
- 改善格式化、导入补全与编辑器行为，保留工作区信任要求。
- 与 Ku 0.0.20 配套发布；重新构建 VSIX。

# Changelog

## 0.0.19 — diagnostic queue follow-up (2026-11-01)

- Preserve clean queued checks, their original waiters and manual reveal intent when another document changes or saves.
- Requeue cancelled clean active checks after the old process exits, without reviving dirty, closed or superseded requests. Existing pending work keeps priority; the two-job limit remains unchanged.
- Verify the A/B active + C manual pending + unrelated D edit sequence, repeated edits, clean saves with automatic checks off, close/dirty cancellation, configuration reset and latest-request replacement.

## 0.0.19 — local extension hardening (2026-11-01)

- Run, IR, build and C-source emission use VS Code process tasks with intact paths and save-failure handling; loose files use a direct terminal executable.
- Resource-scoped CLI selection supports explicit/relative/home/workspace paths, validates Ku version output, and reports invalid explicit configuration.
- Saved-file diagnostic scheduling cancels stale work, bounds concurrency, clears closed/dirty documents and preserves contributions from multiple roots.
- Local import completion preserves directory prefixes and matching quotes; import ranges and named aliases are corrected.
- Formatting protects strings/comments and multiline literal contents, preserves line endings, and respects indentation options.
- Document actual command semantics, CLI installation/toolchain requirements, heuristic limitations and Restricted Mode behavior.
- Package compiled output with no runtime dependencies; reuse existing tests and add explicit lint/typecheck/build/package scripts.

This is an independently committed integration candidate based on `f85f0added0ff62953d961e47c65474b1a9871a8`. No CLI protocol, language core, SDK, public release asset or daily installation is changed by this delivery.
