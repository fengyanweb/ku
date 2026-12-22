# Ku 编译器子集与项目入口

在独立安装目录运行下面的命令。用户构建需要 C11 工具链，保留同级的 `bin/ku-runtime.d`。日常检查、输出 IR、生成 C、编译和链接由 Ku 入口执行，无需 Python、Rust、Cargo 或完整版 Ku。这里只处理本机可信、在编译过程中不会被其他进程修改的项目。

```sh
S=/absolute/path/to/stage5
"$S/bin/ku-stage5" check ./src/main.ku --root .
"$S/bin/ku-stage5" ir ./src/main.ku --root .
"$S/bin/ku-stage5" build ./src/main.ku --root . -o ./app
./app
"$S/bin/ku-stage5" emit-c ./src/main.ku --root . -o ./c-output
cc -std=c11 -O2 -I./c-output/include ./c-output/provider-*/unit.c -o ./from-c
./from-c
```

入口路径相对于调用目录，默认根目录是入口文件所在目录。入口和依赖限根内的普通文件。相对导入可省略 `.ku`。输出路径不能已存在。构建工具用独立参数传递路径，不拼接 shell 命令。

可用这个两文件例子逐条运行上面的命令，两个程序都应打印 6。

`src/main.ku`

```ku
import { Sum } from "../lib/math"
fn main() { println(Sum(6)) }
```

`lib/math.ku`

```ku
fn Sum(n: int): int {
    i = 0
    total = 0
    while (i < n) {
        if (i % 2 == 0) { total = total + i }
        i = i + 1
    }
    return total
}
```

## 如何复建

从仓库根或独立安装根执行。制作和审计独立安装才需要 Python 3.9+、Git、Stage 0 开发版 Ku 和支持 ASan/UBSan 的 C11 工具链。首次从源码树导出需要本地 Git 对象库内已有 `core.json` 的基准提交，安装副本自带校验后的全部输入。不会拉取远端、切换分支或修改工作树和索引。暂存目录需要足够空间保留两代逐函数 C、类型计划、构建记录和严格测试结果。每次使用新输出路径，已完成的代只有在来源、工具身份和文件摘要完全相同时允许复用。

```sh
KU=/absolute/path/to/dev/ku
WORK="$(mktemp -d)"
python3 -B bootstrap/stage5/prepare.py "$WORK/core" --ku "$KU" --cc clang --verify "$WORK/proof"
python3 -B bootstrap/stage5/install.py --ku "$KU" --verified "$WORK/proof" --out "$WORK/stage5"
python3 -B bootstrap/stage5/verify_cases.py "$WORK/stage5" --sanitizers
```

`core.json` 绑定原有 Ku 编译器项目的精确源码及宿主工具。独立快照仅包含本编译器的依赖闭包，避免覆盖当前分支的 Stage 1–4。额外的 result.ku 和 try_read.ku 是验收器运行的示例，单列摘要，不参与编译器构建。导出时按校验清单应用下列变更。

- `frontend.patch`、`specialize.ku.in` 和 `shapes.ku.in` 为同一份快照加入单行控制流、受限泛型与联合类型特化、可证明的固定字段对象、受检整数负号、递增循环和按需 CLI 输入。仅当直接调用均能证明同一种标量实参时才收窄，动态键、逃逸或所有权不明确的记录不会强制转型。
- `remainder.patch` 在链接单元的整数运算中实现取余。保留求值顺序，除零和最小有符号整数对 -1 取余都先走已有错误清理。
- `seed.patch` 只将 POSIX 的临时种子宿主这个大型单翻译单元改为 `-O1 -fno-inline-functions`。Stage 2、3 和应用仍按独立 C11 单元执行 `-O2`、警告即错误和 ABI 核对。

`prepare.py` 对全部输入验 SHA-256，创建本地临时 Git 对象库，固定快照提交，以便逐代逐文件读回相同的字节。现有 Rust 版 Ku 从该快照的 `BootstrapEntry` 构建 Stage 1。Stage 1 和 Stage 2 分别读取同一组 Ku 编译器源码，解析项目、检查类型并为可达函数生成 C 和带类型的链接计划。独立验收使用已有 Python 工具冻结输入、解析依赖清单、组装受校验的 ABI 别名、调度 C 编译器并核对产物。两个后续阶段都不会通过 Rust 版 Ku 生成 Ku 源码的 C。C 宿主和少数标准库桥接随输入保留。验证还会从真实编译器执行多文件正反例、所有权及回调回归，并要求 ASan 和 UBSan 可用。

`proof/summary.json` 分列逐函数 C、类型计划、目标文件以及可执行文件是否逐字节一致。安装时重新核对输入、生产者、各代制品、逐函数 C 和计划，安装 Stage 3 的普通 O2 可执行文件。保留 `bootstrap/stage5/chain.json` 及包内 `sha256.json`。Ku 项目扫描器的构建者单列为 `graph_ku_sha256`，可与编译器种子不同。

## 独立编译器重建

```sh
"$S/bin/ku-stage5" build-core --host-check --cc clang
"$S/bin/ku-stage5" build-core --cc clang -o ./next
```

完整命令从已安装快照重建同一套核心源码，逐单元核对 C 和类型计划摘要。输出目录必须不存在。仅检查宿主接口的 `--host-check` 不代表完成重建。通过清单核验的本地路径依赖可用 `--root` 指明项目根。入口包和被依赖的包都应保留原有 `ku.mod` 与对应的锁定信息。

## 应用文件和独立验证

使用 `build` 时，相对数据路径以入口文件所在目录为基准。编译器只在使用文件读写或建目录的应用中记录从可执行文件目录到入口目录的相对位置。分发时保留两者的目录关系，运行无需源码。使用 `emit-c` 手动链接时，文件操作沿用可移植 C 输出的工作目录约定。`fs.cwd()` 返回进程工作目录。

通过链接计划按需加入 `fs.read`、`fs.write`（含 `fs.try_write`）和 `fs.mkdir`。写文件和建目录使用正式 C 实现和借用参数，错误通过 `null!` 传递。写入覆盖原文件，不提供多文件事务。以下命令核对搬移、错误路径及错误绑定。

```sh
python3 -B bootstrap/stage5/driver/tests/verify_fs_effects.py "$S" --ku "$KU"
python3 -B bootstrap/stage5/driver/tests/verify_fs_rejections.py "$S"
python3 -B bootstrap/stage5/verify_fs.py --core "$S/bootstrap/stage5/core" --runtime "$S/bootstrap/stage5/runtime" --sanitizers
```

在源码根目录验证独立安装。`KU` 指向正式后端的开发 CLI，`S` 指向同级的 `stage5` 文件夹，`OUT` 是尚未创建的记录目录。

```sh
python3 -B bootstrap/stage5/driver/tests/verify_read_base.py "$S" --ku "$KU"
python3 -B bootstrap/stage5/verify_compat.py "$S" "$OUT"
python3 -B bootstrap/stage5/verify_differential.py "$(dirname "$KU")" "$OUT" "$OUT/comparison.jsonl"
```

兼容性表把语法解析、特化、可达语义检查、IR 与生成 C 的一致性、链接和执行分开。没有应用入口的库只记录项目绑定。差分脚本只执行先前已匹配且有已知输出的用例，分开记录编译与应用运行的资源消耗。单次运行不能证明性能优劣。

## 能力边界

- 链接模式可读取实参位置的匿名函数。对捕获的外层形参仍禁止赋值。函数体能解析并不保证对应的异步运行时或服务接口已经可用。
- 可以移交所有者的字符串数组字段并遍历仍然有效的字段。借用值不能逃逸，已移交字段不能再次使用。倒序循环只接受能证明索引逐次递减的形式。
- `fs.exists` 使用与原生编译器相同的路径判定，只有调用该函数才链接对应实现。它不能替代要求普通文件或目录的检查。
- 只有可静态求值的 JSON 对象才能在编译时直接编码。允许独立调用 `json.encode` 或 `json.stringify`，无需先调用 `json.decode`。

- 支持对可读数组视图调用 `array.len` 和 `array.is_empty`。两者均只读取一次数组，不移交所有权。可用 `python3 -B bootstrap/stage5/driver/tests/verify_array.py "$S" --ku "$KU"` 对照原始 CLI 模板、作用域、移交和类型错误。支持接收命令行返回的字符串数组，仍不支持任意字符串数组字面量。
- 单文件标量子集支持整数、浮点、布尔值、含 null 的扁平联合、函数调用、分支和递归。逻辑运算支持取反和短路。编译时检查两侧的类型，运行时仅在需要时求右侧的值。只读标量形参保留原有类型标签，不允许经绑定拷贝写回。直接比较变量与 null 时会细化分支中的读取类型。写入后清除细化，分支结束时仅保留所有可达路径的共同结论。先检查声明的类型，再按运行时标签执行运算。`ir` 中的 `numeric_types` 保留类型信息。仅支持明确的标量形式，最多 4096 个语法节点。分支使用独立词法作用域。带类型的局部声明可以遮蔽外层变量，普通赋值更新最近的同名绑定。此路径位于 Ku 启动器中，未计入可自编译的核心模块。
- 标量路径支持字符串常量、显式转换和含字符串的扁平联合。按字节长度处理内嵌零字符。字符串移交按可达分支合并，参数借用持续到对应调用结束。动态字符串拼接仍交给原有后端，带标签的动态拼接和通用堆对象仍有缺口。仅在用到文本时生成相关表示。
- 在源码根目录运行 `python3 -B bootstrap/stage5/verify_numeric.py "$S" --ku "$KU"` 可核对原始数值样例及额外正反例。安装时用 `--cc` 选择验收时使用的 C 编译器，默认 `clang`。安装程序逐项核对入口路径、版本和目标，使用可信本地工具，不能靠外部收据指定待执行程序。

- `graph.ku` 沿用当前分支的词法器、导入解析和路径规范化模块，发现多层文件依赖并拒绝循环引用。最多 64 个模块，每模块最多 64 条导入，清单总长 32 KiB，单路径最多 512 字节。独立的应用构建器限制 768 个函数提供单元，专用编译器自举验证上限为 900。
- `check` 执行项目绑定、签名检查及从零参数 `main` 可达的函数生成和链接计划核对。未调用函数没有全部执行代码生成检查。C 编译仍可能检测出平台 ABI 等问题。
- `flow.ku.in` 是独立的 Ku 模块，安装时原样放入快照的源码副本中，按 `flow.ku` 编译。只复用来源、声明和类型身份一致的解析器 C 单元，新增函数由独立 Ku 核心生成。`ir` 从同一项目副本输出函数类型、依赖、C 摘要及结构化表达式指令。每文件内的结果编号从 1 开始，`span` 记录 UTF-8 字节区间。立即操作数在 `args`，短路右侧、循环条件与循环体、条件分支、匹配分支和异常清理分支在 `regions` 中分别保存。未单独降低的语法结点保留为 `syntax`。装配时检查后序引用、单一归属和导出函数对应关系。这条观察路径不改写已有 C 发射器，也没有替代完整 Ku 的语义 IR。
- 这是可自编译的 Ku **子集编译器核心**。它支持实际编译器用到的控制流、结构体、集合和有界回调等组合，对未支持的表达式会报错。它没有完整替代当前产品编译器的泛型、动态对象、异步运行时、依赖管理及外库能力。外围图扫描器和 Ku 启动器仍由开发版 Ku 单独构建，启动器通过本地 C 接口创建子进程。不能据此宣称全量语言或整个工具链已用 Ku 自举。
- 程序入口独立于默认 `ku`。该安装方式面向 macOS 和 Linux，不接管日常安装。Windows 启动器尚未在本路径验证。

### 独立入口的额外降低路径

当既有布局无法表示源程序时，入口可对原声明树做有限特化。原始节点和类型记录可分别在 `ir` 的 `operations`、`product_types` 中核对。常规链接路径仍然优先。有限特化支持已知形状的嵌套数组、对象、记录、枚举载荷、直接命名空间导入和可静态确定目标的回调。捕获按词法绑定槽引用，重复创建闭包时各自保留对应的槽。动态对象模块单独处理同质整数表和字符串表。命令行字符串数组可以直接编码为 JSON。主项目本地 C 接口仅覆盖已经验证的主模块签名和文件集合。

纯计算异步入口仅支持有限、直接等待的子调用。生成的独立状态机在进入和返回时让出，保留跨挂起值，检查深度和推进次数。取消与过期由轮询调用者传入，独立命令行没有外部取消句柄。并发子任务、任意等待源、动态网络和数据库任务仍需完整的产品编译器。普通标量程序不链接这套支持。

运行 `python3 -B bootstrap/stage5/driver/tests/verify_products.py "$S" --ku "$KU"` 可独立检查额外正反例和消毒器下的状态流转。完整的 156 个固定输入和 31 个工程仍使用原兼容性入口。兼容性报告保留旧布局拒绝原因，并单独核对替代降低的类型证据和原声明树。仅解析成功或库绑定成功不计为应用运行匹配。

### 由 Ku 独立重建前端

在空目录下使用已安装的编译器和系统 C 工具链，可以从随包 Ku 源码构建新的声明及 IR 读取器。

```sh
"$S/bin/ku-stage5" build-flow --cc clang -o "$PWD/ku-flow-next"
printf 'declared' > mode
printf 'fn main() { println(42) }\n' > module.ku
./ku-flow-next
```

`build-flow` 核对安装清单和前端源码，通过核心解析器的 `ParseScannedTokens` 入口读取标记流。源码内容与清单不符时停止构建。它保留编译工具从工作目录读取 `mode` 与 `module.ku` 的约定。一般应用的文件定位不变。输出必须是新路径，不覆盖当前前端。现有 Ku 核心负责编译，新读取器在临时目录内检查全部模块的 IR，通过后才写入目标文件，重建时无需旧读取器，图扫描器和启动器仍来自 Stage 0。此命令无需 Python 进行构建编排，也不调用 Rust 编译器、Runner 或解释器。

在源码仓库可运行 `python3 -B bootstrap/stage5/driver/tests/verify_frontend.py "$S"` 核对拒绝覆盖、输入损坏、临时目录回收、语法树、链接输出和诊断。已有独立产物时可以追加 `--rebuilt /absolute/path/to/ku-flow-next` 只做验证。

### 单模块同步 HTTP

声明树能检查直接注册的同步处理函数，生成文本、HTML、空响应或已检查的 JSON 响应。编译时保留请求借用与移交的区别。应用只在使用这条路径时链接服务运行时。异步请求、自由捕获以及未覆盖的语法组合仍需单独验证。

安装时 `copy_http.py` 用 `sync-http.in` 和固定的原生 C 运行时源码拼出独立的头文件，核对每份输入及最终摘要。模板来自 0.0.21 开发引导器的同步服务 ABI，去除了所有应用声明和函数体。未知回调保留完整请求，不启用短处理或 JSON 快捷判断。应用构建使用 Ku 生成的处理器和系统 C 编译器。

在源码树执行 `python3 bootstrap/stage5/verify_sync_http.py "$STAGE" --ku "$STAGE0" --fixtures "$FIXTURES"` 可校验独立生成器、安装入口、原始示例、路由 IR、编链接和错误拒绝。该命令使用显式引导器作对照，整个检查不启动监听。
