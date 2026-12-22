---
title: Project and contribution
description: Ku project status, public source, licensing boundaries, and reproducible issue reports.
kuVersion: '0.0.21'
verifiedAt: '2026-12-11'
sources:
  [
    'README.md',
    'Cargo.toml',
    'LICENSE',
    'editors/vscode-ku/package.json',
    'docs/v0.0.21.en.md',
    'docs/syntax.md',
  ]
slug: en/v0.0.21/docs/project
---

Ku is a programming language for command-line tools, asynchronous HTTP services, and PostgreSQL applications. The `ku` CLI compiles to native executables by default and supports interpreted execution and explicit Runner builds. The current release is 0.0.21.

<span id="license"></span>

## Source and licensing

Ku and its VS Code extension are released under **Apache-2.0**. See the [source](https://github.com/fengyanweb/ku), [0.0.21 release](https://github.com/fengyanweb/ku/releases/tag/v0.0.21), [license text](https://github.com/fengyanweb/ku/blob/v0.0.21/LICENSE), and [separate VS Code extension](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language).

Third-party components retain their own licenses. Release packages include the corresponding license texts and notices.

## Report a problem

Use the repository's [Issues](https://github.com/fengyanweb/ku/issues) for reproducible reports. Include:

Email feedback: [kagura.gc@qq.com](mailto:kagura.gc@qq.com)

- Ku version, Git commit for development sources, and target system / architecture.
- Full command, backend, and minimal `.ku` source.
- Complete diagnostic or structured Error, expected output, and actual output.
- Rust / C toolchain versions for build issues, and whether local imports are involved.

Do not submit tokens, passwords, real connection strings, or logs containing sensitive business data. Performance reports should include environment, workload, measurement method, and raw results. One successful sample does not establish production throughput.

## Before contributing

The [syntax reference](https://github.com/fengyanweb/ku/blob/v0.0.21/docs/syntax.md) and [language semantics](https://github.com/fengyanweb/ku/blob/v0.0.21/docs/semantics.md) define language behavior. Distinguish published behavior from development branch changes when choosing a contribution.

Keep changes focused and explain reproduction, cause, scope, and validation. Code, documentation and examples should target the same version. Maintainers review proposed changes before merging.

Run a Ku example in the [Playground](/en/playground/) or [install the CLI](https://ku-lang.com/en/docs/install/) to build and run programs locally.
