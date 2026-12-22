---
title: VS Code
description: Install the Ku extension and configure running, checking, formatting and completion.
kuVersion: '0.0.22'
verifiedAt: '2026-12-22'
sources:
  [
    'editors/vscode-ku/package.json',
    'editors/vscode-ku/README.md',
    'editors/vscode-ku/src/language.ts',
    'editors/vscode-ku/src/completionModel.ts',
    '.github/scripts/export-release.py',
  ]
---

The Ku extension provides syntax highlighting, snippets, completion, formatting and compiler diagnostics for VS Code 1.85 or newer. Install the [Ku CLI](/en/docs/install/) as well; the extension invokes it to check and run programs.

## Install

Search for **ku-lang.ku-language** in the VS Code Extensions view to install it, or open its [Visual Studio Marketplace page](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language).

Download the [0.0.22 VSIX](https://github.com/fengyanweb/ku/releases/download/v0.0.22/ku-language-0.0.22.vsix) and install it from the Extensions menu, or run this command.

```sh
code --install-extension ./ku-language-0.0.22.vsix
```

## Select the Ku executable

Put `ku` on your `PATH`, or set **Ku: Executable Path** to its full path. For example, on macOS:

```json
{
  "ku.executablePath": "/Users/you/tools/ku/ku"
}
```

On Windows, select `ku.exe`. Keep the other files from the extracted archive in their original relative locations. Run **Ku: Show Version** to check the executable the extension finds. The status bar also compares the CLI and extension versions.

## Check and run a program

Save this as `hello.ku`:

```ku
fn main() {
    println("Hello, Ku!")
}
```

Use **Ku: Check Current File**, then **Ku Run**. Compiler diagnostics appear in **Problems**, and command output appears in the Ku output channel or terminal. Checking on open and save is enabled by default. Checking on every edit is optional through `ku.checkOnChange`.

| Command                | Purpose                                   |
| ---------------------- | ----------------------------------------- |
| Ku Run                 | Run the current `.ku` file with `main()`  |
| Ku: Check Current File | Check syntax and types                    |
| Ku: Show IR            | Inspect the intermediate representation   |
| Ku: Build Current File | Build with the CLI's default build path   |
| Ku: Build Native C     | Generate C source (without linking)       |
| Ku: Package GC         | Run the CLI package-cache cleanup command |
| Ku: Show Version       | Show the resolved CLI version             |

Format with **Format Document**, or save with `editor.formatOnSave` enabled. The extension also supports `ku.mod` / `ku.lock` highlighting, local and imported definitions, an outline, import completion and quick fixes for selected diagnostics.

## Completion and examples

Type `http.` for HTTP helpers, `time.` for date and clock operations, or `json.` for encoding and decoding. HTTP constructors are inserted as `http.service()` / `http.server()`. The `http.server` snippet creates a complete server; see the [HTTP reference](/en/docs/stdlib/http/) for its API and runnable examples.

Suggestions follow generic calls and callback results. Go to Definition can open imported declarations. Find References and Rename work on local variables and function parameters within one document. Template references, shorthand fields or name conflicts can prevent a rename. With checks on save enabled, saving a module refreshes open, saved files that import it directly.

## Update

Reload VS Code after updating the extension. Run **Ku: Show Version** to check the extension version, CLI path and CLI version. Compatible CLIs also report the SDK identity.

To build an executable, run `ku build --backend c main.ku -o app` in a terminal; use `app.exe` on Windows.
