# Ku VS Code 插件

[English](https://ku-lang.com/en/docs/tools/vscode/)

使用 **Ku Programming Language**（`ku-lang.ku-language`）在 VS Code 里编辑 Ku 文件、查看错误、运行和构建项目。

## 安装和选择 CLI

插件与 [Ku CLI 和配套 SDK](https://ku-lang.com/zh-cn/docs/install/) 需要分别安装。离线安装时，在扩展视图中选择“从 VSIX 安装”，打开 `ku-language-0.0.22.vsix`。

命令 **Ku：选择可执行文件** 可选择 `ku` 或 Windows 的 `ku.exe`。状态栏及 Show Version 显示实际工具路径、CLI 版本和插件版本。主动执行 Show Version 时还会解析符号链接，并在 CLI 支持时显示 SDK 源码身份；完整 build identity 记录在 Ku 输出中，旧 CLI 仍可显示版本。插件不替换 SDK，不更改 PATH。

沿用 `ku.executablePath`、`checkOnOpen`、`checkOnSave`、`checkOnChange`。可执行路径支持中文、空格、`${workspaceFolder}`、`${userHome}`、`~/` 和相对工作区路径，不加 shell 引号/参数。显式设置错误会提示选择，不会偷偷改用别的 SDK。留空按扩展宿主 PATH、所属工作区 release/target 目录查找。远程窗口需要远端 CLI。缺 CLI 和受限模式均可静态编辑，工具执行需要信任工作区。

## 补全、签名和跳转

- 在项目内，`import "models"` 从 `ku.mod` 的源码根目录查找并直接引入公开声明。要写 `m.Make()`，请用 `import m from "models"`。写 `./models` 可选择同目录文件。路径补全和跳转使用相同的根目录规则，每次列出路径最多检查当前目录的 512 项。
- 开启保存检查时，保存本地模块也会复查已打开、已保存且直接导入该模块的文件。补全使用模块已保存的内容。未保存的改动、间接依赖和外部修改可能需要保存后手动检查调用文件。
- 在 Ku 0.0.22 中使用 `import { cli } from "std"`，在同步入口 `fn main(): null!` 中通过 `args = cli.args()?` 读取字符串数组。异步函数需要参数时，从同步入口传入。需要参数时在终端执行 `ku run -- "采访 中文.srt"`。Run 按钮不附加程序参数。
- 在当前文档内查找普通局部变量和函数参数的引用，按 F2 重命名。遇到绑定不明、字段简写、模板内引用或命名冲突时会拒绝更名。跨项目公开接口不在更名范围内。
- 在 `map` 中使用带类型的回调，把整数映射为字符串后，结果数组可补全 `join`。将鼠标悬停在泛型调用的结果变量上可查看推导的类型。
- 在异步 HTTP 处理器里输入 `req.query[key].` 可查看 `trim`、`split` 等字符串方法。插件也提供数学函数、文件属性及数字转换提示。
- 识别词法作用域、函数参数/局部声明、闭包别名；同名局部变量不跳到另一个函数。
- 从 struct、对象字面量、已知函数返回、Task/await/Result 解包推导真实字段；支持嵌套解构、字段重命名、默认值、rest 和可选字段访问。未知或分支冲突的类型不编造字段。
- 标准库提示来自紧凑的已核对元数据：time 日期/Duration 及重载、array concat/first/last、HTTP service/client/request/response、普通/typed PG，以及 async 函数内已有的 PG query 路径；没有虚构 query_async 接口。
- 高亮和片段覆盖上述结构化异步语法。非 import 字符串和注释内不弹代码补全。
- 格式化保护中文、emoji、字符串、模板、多行内容与注释，遵循换行符和缩进设置。真实 structured HTTP、async HTTP/PG 示例格式化后仍通过 check，第二次不再变化。

补全使用按文档版本缓存的本地模型。动态对象和复杂控制流的类型有时无法推导。旧版 Ku 0.0.21 CLI 可能拒绝 `cli.args()`、`std.math` 等新接口。用 **Check Current File** 核对当前工具链是否支持。

## 运行、检查和构建

Run 使用可输入的集成进程终端，编辑器按钮针对当前文件，资源管理器右键针对被点的文件。先保存再执行，取消/保存失败即停止。项目内采用最近 ku.mod 的目录；单文件也能工作。

| 入口 | 实际行为 |
| --- | --- |
| Ku Run | `ku run FILE`，终端保留 stdin。 |
| Check Current File | `ku check --json FILE`，诊断进 Problems；命令、cwd 和错误进 Ku 输出。 |
| Build Current File | `ku build FILE`，服从 CLI 默认后端；Ku 0.0.22 默认生成原生程序。 |
| Ku：构建选项 | 一个选择器提供 CLI 已支持的默认、Release、锁定依赖、Runner；Runner 先检查匹配工具链。 |
| Show IR | `ku ir FILE`。 |
| Emit Native C Source | 保留 `ku build --native FILE`，兼容形式仅生成 C。 |
| Package GC | 用户主动触发项目依赖缓存回收。 |
| Ku：安装依赖 | 用户主动调用 `ku i` 恢复、输入来源或选择本地文件/目录。 |

构建非 ku.mod main 的文件时，会让用户选择 CLI 要求的显式输出路径，仍不改后端。

构建、IR 和安装输出同步到任务终端及 Ku 输出；后者遮蔽常见凭据字段。停止任务或关闭终端只终止本次进程树。插件不把运行称为断点调试。

Ku 0.0.22 支持在 Run 的集成终端使用 `input()` 和 `input(prompt)`。选择旧 CLI 时，可用功能取决于该 CLI 和匹配的 SDK。

## 第三方依赖

项目需有真实 ku.mod/ku.lock。主动执行“Ku：安装依赖”，可选择恢复，输入 CLI 接受的来源，或选择本地 Ku 包/Python 文件；清单与锁由 CLI 管理。可用 `./vendor/pysubs2` 这样的本地小包离线复现；Git、PyPI 来源按所选 CLI 的 `ku help i` 配置。

安装后，`import { … } from "@pysubs2/time"` 只提示该项目锁定包实际公开的导出。能读到 Ku 源码或生成绑定声明时才能跳转，不使用其他项目缓存中的同名版本。缺锁、失配或缺缓存时，悬停 import 可查看原因和手动恢复步骤；二进制包不伪造声明位置。

打开、保存、补全、跳转不会自动安装、联网、起服务或连接数据库；受限工作区只提供静态浏览和编辑。

## 五分钟例子

先选择 CLI，在中文或带空格目录保存以下文件。在 `reply = Make()` 后另起一行输入 `reply.` 查看 `title`、`count` 字段，然后删除临时输入；悬停 `reply`，对 `name` 跳转；随后使用 Run、Check、Build。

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

此例输出 `你好🙂` 和 `2`。

## 修正字段拼写

例如，结构体字段为 `due_date`，引用时误写为 `due_data`。保存后在 Problems 查看编译器的拼写建议，选择快速修复可只替换字段名。标准库模块或本地导入路径有唯一建议且能核对时也会提供快速修复。编辑后保存即可重新检查。编译器提供相关位置时，还可跳转到所有权移交处或期望的参数声明。

## 开发与验收

使用 Node.js 20 或更新版本及 npm，依次执行 `npm ci --ignore-scripts`、`npm run lint`、`npm run typecheck`、`npm test` 和 `npm run build`，再执行 `npm run package -- --out /输出目录/ku-language-0.0.22.vsix`。归档包含编译后的插件、语法、片段、文档及 Apache-2.0 许可声明。[Ku 源码](https://github.com/fengyanweb/ku)
