# Ku Programming Language for VS Code

[中文说明](https://ku-lang.com/zh-cn/docs/tools/vscode/)

Use **Ku Programming Language** (`ku-lang.ku-language`) to edit Ku files, check errors, and run or build a project from VS Code.

## Install and choose Ku

Install the extension and [install the Ku CLI and its matching SDK](https://ku-lang.com/en/docs/install/) separately. For an offline install, choose **Extensions → Install from VSIX** and select `ku-language-0.0.22.vsix`.

Run **Ku：选择可执行文件** to pick an installed `ku` or Windows `ku.exe`. The status bar and **Ku: Show Version** show the actual executable path, CLI version and extension version. Explicit Show Version also resolves symlinks and, when supported, displays the SDK source identity; full build identities are recorded in Ku Output. Older CLIs retain their version display. The extension does not install or replace an SDK or alter PATH.

The existing resource setting `ku.executablePath` is preserved. It accepts Chinese/space-containing paths, `${workspaceFolder}`, `${userHome}`, `~/` and workspace-relative paths without shell quoting or arguments. An invalid explicit path is reported, without falling back to another SDK. When empty, discovery checks the extension host PATH and the containing workspace's release/target locations. Remote windows require a remote CLI. Static editing remains available without a CLI and in Restricted Mode; tool execution requires a trusted workspace.

## What the editor understands

- In a project, `import "models"` looks under the `ku.mod` source root and exposes public declarations directly. Use `import m from "models"` for `m.Make()`, or `./models` to select a sibling. Path suggestions and Go to Definition use the same root. Local path suggestions inspect up to 512 entries in the selected directory.
- With save checks enabled, saving a local module refreshes open, saved files that directly import it. Suggestions use the saved module source. Changes in unsaved imports, transitive dependents and files changed outside the editor may require saving or checking the caller.
- In Ku 0.0.22, add `import { cli } from "std"` and read `args = cli.args()?` in a synchronous `fn main(): null!`. Pass the arguments to any async functions that need them. For arguments use the integrated terminal with `ku run -- "demo file.srt"`. The Run button supplies no extra arguments.
- Find References and Rename work on ordinary local variables and function parameters in one document. Unsupported syntax, shorthand fields, template references and name conflicts can prevent a rename.
- For typed callbacks, completion follows the result of `map`. Mapping integers to strings makes `join` available on the resulting string array. Hover a generic call's result to inspect the inferred type.
- In an async HTTP handler, type `req.query[key].` to see string methods such as `trim` and `split`. The editor also lists math functions, file metadata and numeric conversions.
- Local lexical scopes, parameters, declarations, closures and aliases. Go to Definition respects function/block boundaries.
- Structs and literal object fields; known function return types, async Task and Result unwrapping; nested destructuring with renamed/default/rest bindings and optional `?.` access. Unknown or conflicting types do not receive invented fields.
- Signature help and hover metadata for the delivered time Date/Time/Duration overloads, non-consuming array concat/first/last, HTTP service/client/request/response, ordinary and typed PG, and asynchronous PG calls. A PG client's query inside an async function is the existing async runtime path; it is not a new `query_async` API.
- Highlighting/snippets for structured asynchronous code, Result, nullable fields and rest patterns. Completion in comments and ordinary strings is suppressed, with import paths handled separately.
- Formatting preserves strings, multiline literals, comment text, CRLF and indentation options. It leaves unfinished literals alone. Existing structured HTTP and async HTTP/PG examples were checked before/after formatting and for a second identical formatting pass.

Suggestions come from a local model cached by document version. The older Ku 0.0.21 CLI can reject newer suggestions such as `cli.args()` or `std.math`. Use **Check Current File** to verify support in the selected toolchain. Dynamic JSON and complex control flow can require compiler diagnostics for an accurate result.

## Run, check, build and tools

Existing command IDs and user check settings are preserved. Run uses an interactive integrated process terminal, targeting the active editor or the file clicked in Explorer, and saves dirty content first. Cancelling or failing a save stops the command. In a multi-root workspace commands use the containing Ku project; loose files use their directory.

| Command | CLI behavior |
| --- | --- |
| Ku Run | `ku run FILE`; interactive stdin belongs to this terminal. |
| Check Current File | `ku check --json FILE`; Problems shows compiler diagnostics, Ku Output shows command/cwd/errors. |
| Build Current File | `ku build FILE`; follows the chosen CLI's default backend. Ku 0.0.22 defaults to native. |
| Ku：构建选项 | One picker for supported default/Release/locked/Runner choices; Runner requires its matching toolchain doctor check. |
| Show IR | `ku ir FILE`. |
| Emit Native C Source | Existing `ku build --native FILE` compatibility form; emits C only. |
| Package GC | Existing project cache collection command; invoke deliberately. |
| Ku：安装依赖 | Explicit `ku i` restore or source selection; supports source text and local file/directory selection when the chosen CLI supports it. |

When a package file is not its ku.mod main entry, Build asks for the explicit output path required by the CLI; the backend remains unchanged.

Build/IR/install tools tee output to the task terminal and Ku Output, with common credential patterns redacted in the latter. Stop a task/terminal to stop its own process tree. The extension does not call a Run action “debugging” and does not provide breakpoints.

Ku 0.0.22 supports `input()` and `input(prompt)` in the integrated Run terminal. With older CLIs, available features follow the selected CLI and SDK.

## Locked packages

Open a real Ku project with `ku.mod` and `ku.lock`, then run **Ku：安装依赖** deliberately to restore or add a dependency. The CLI owns manifest and lock updates. A reproducible local source such as `./vendor/pysubs2` works without registry/network access; Git/PyPI sources follow `ku help i` and may need additional CLI configuration.

After a package is installed, import completion lists actual public exports, for example `import { FromMs } from "@pysubs2/time"` when that package really exports `FromMs`. Navigation uses the current project's lock identity and readable Ku sources/generated binding declarations. It does not select another version from a neighbouring project. Missing/mismatched locks or caches explain the problem and suggest an explicit restore; hovering an import displays the detail. Binary-only packages have no fabricated source target.

Opening, saving, completing or navigating never installs packages, starts services, connects to a database or fetches from the network. Restricted Mode preserves static browsing but does not launch a workspace executable, check, build or install dependencies.

## Five-minute example

1. Select your installed CLI and save this as a `.ku` file, including in a Chinese/space-containing folder.
2. Type `reply.` after the `reply = Make()` line to inspect its `title` and `count` fields, then remove that temporary line. Hover `reply` and use Go to Definition on `name`.
3. Click Run, then Check and Build. Review the actual tool path/version in the status bar or Show Version.

```ku
struct Reply { title: str, count: int }

fn Make(): Reply {
    return Reply { title: "你好🙂", count: 2 }
}

fn main() {
    reply = Make()
    {title: name, count: number} = reply
    println(name)
    println(number)
}
```

This example prints `你好🙂` and `2`.

## Correct a field name

For a struct that declares `due_date`, save a reference to `due_data` and use Quick Fix on the compiler suggestion. The edit changes only the misspelled field. A single compiler suggestion for a standard module or an existing sibling import path can also offer a quick fix. Save to recheck the change. Related locations let you jump to an ownership transfer or an expected parameter declaration when the CLI supplies them.

## Development and verification

From this directory, use Node.js 20 or later and npm. Set the output path to an empty packaging directory.

```sh
npm ci --ignore-scripts
npm run lint
npm run typecheck
npm test
npm run build
npm run package -- --out ku-language-0.0.22.vsix
```

The VSIX ships compiled editor code, grammars, snippets, documentation and Apache-2.0 notices. [Ku repository](https://github.com/fengyanweb/ku)
