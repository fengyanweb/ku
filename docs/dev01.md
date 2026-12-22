# Ku 本地开发版

以下接口保留 0.0.21 版本号，只由本开发分支和匹配 SDK 提供。普通 `ku` 保持指向稳定版。请把 `KU` 设为开发版文件的绝对路径，运行 `"$KU" doctor --backend runner --json` 核对提交与配套 SDK。

- [参数与模板](cli-args.md) · `"$KU" run --locked src/main.ku -- arg`。默认构建使用 native，显式 `--backend runner` 需要 SDK 匹配的 Rust 工具链。
- `"$KU" test` 在项目源码根目录及 tests/ 递归发现 `*_test.ku`，忽略隐藏目录与符号链接，依次调用本开发版的 run。依赖导入仍遵循 ku.mod 的源码根目录，推荐把有依赖的测试放在 src/tests/。可选单文件以及互斥的 --locked 或 --offline。只运行可信项目。每个测试独立进程，标准输入关闭，时限 30 秒，任一失败或没有测试都返回非零。
- `"$KU" fmt --check` 仅报告差异，去掉 --check 才在原位置写入。也可指定一个 .ku 文件。只根据花括号缩进首个代码词，不整理字符串、注释、行尾或表达式内部空格。按文件提交，词法标记必须保持一致。
- 同步入口使用 `fs.cwd()?`、`fs.is_file(path)`、`fs.mkdir(path)?`、`fs.write_new(path,text)?`、`fs.write_pair(path,text,path2,text2)?`。is_file 不跟随最后一级符号链接，目录创建只处理最后一级。安全写入需要普通可写目录与硬链接，不覆盖既有文件。用户输入路径应以 cwd 拼成绝对路径，普通 fs 相对路径仍遵循原项目资源规则。
- [字幕 CLI 和回环服务](../apps/subtool/README.md) · [可选本地进程桥接](../apps/devtools/README.md)。不要将进程接口暴露给外来请求。

Development-only commands and APIs. Use the matching CLI and SDK. Run tests under the project source root using `ku test`, or check indentation with `ku fmt --check`. Only run trusted tests. Both commands accept one explicit source path. Project test programs are isolated processes with closed stdin and a 30-second limit. The optional process example has no effect on ordinary builds.
