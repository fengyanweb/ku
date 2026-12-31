# 安装件、验证工具和回退

## 使用哪一套

本机隔离候选 `target/r18/ship18c`，版本字段仍为 0.0.22，研究构建标识为真。Mac ARM64，Apple M1，8 GiB，Darwin 25.5.0，系统 SDK 26.5，Rust 1.99.1。CLI 采用 Rust 解释执行和 LLVM AOT。旧 C 生成器用于已有运行库生产和兼容验证，未恢复为默认用户后端。

|对象|第十七轮 D|第十八轮 C|
|---|---|---|
|产品提交|cff96052ff4f|9fc332dabfe2|
|CLI|66758767eac8|5e042494ddd2|
|SDK bundle|87e6197bf100|4bd768070d33|
|libku.rlib|94755be04bf0|6565438795bd|
|18 个固定对象汇总|ca164fcd72e9|7ffb4041ee18|
|整套文件长度合计 B|250820768|250967424|

多 146656 B，约 0.058%。这是完整研发目录内各文件按路径统计的逻辑长度，含工具与依赖，不能当作官网下载体积或按 APFS 共享块折算的空间。与 D 不同的六个固定对象为 child-http、child-net、net、service-async、service-net、service。组件摘要按文件名排序后汇总。实际完整身份在本机 RELEASE.json、id-ship18c.json 和 VERIFIED.json。

## 组件从哪里来

1. `tools/ku-round18/kit.py` 检查目标、系统 SDK、生产者文件摘要和 `darwin-inputs.json`。对照产品组件表取得 29 项。白名单中有两件工具、LLVM 动态库、三份链接存根、五份归档，另核对日历与 HTTP 两组共六份许可与清单。拒绝目录跳转、链接和摘要变化。外部对象工具与链接器没有从源码重写。
2. 固定运行库在新输出目录生成。以 B 制备驱动框架，当前构建器产出 18 件，生成的身份与实际链接选择匹配。`tools/llvm-task8/layout.py` 依据生产者给出的布局读取任务槽，`tools/llvm-io5/produce.py` 保留工作目录路径合同。缺少可验证结构时失败。最终 CLI 以 Cargo 锁定离线单任务构建，汇集本次 Cargo 的产物清单，按实际使用路径携带配套库。
3. 用 C 自身驱动 `tools/ku-round18/rebuild.py`，18/18 对象和安装版逐字节一致。另有四处 Python 工具格式调整，前后 AST 相同，第二次独立输出 `records/fmtverify` 仍为 18/18。没有据此声称可以从任一空机再制 Rust 静态库、宏、系统 SDK、LLVM 或生产者。
4. 用 `tools/ku-round11/check_kit.py` 复验正常、同大小同时间更改、执行位丢失、缺件、符号链接和恢复。`platform15/last18c` 在独立路径检查组件，缓存与迁移 25 项 33 步，切换记录最后回到 D 的 bundle。管理器离线测试含多进程冲突、损坏、探测和回退。未对日常系统执行升级。版本管理命令与六库业务 worker 管理器各有身份。
5. `tools/llvm-task8/net_contract.py`、`tools/ku-round17/negative.py` 先重建正确样本，再分别删除映射和实现、制造重复、破坏效果描述、删除释放或改坏 ABI。`records/negative-C` 六个错误全部拒绝。`contract.log` 150 个声明是签名核对，不涵盖所有 ABI 或运行时语义。

## 独立使用与恢复

本地在第十八轮工作树找到 `target/r18/ship18c/ku`。将整个 ship18c 当成一套，不混配库文件。用该 CLI 的绝对路径执行 `--version` 和 `doctor --json --backend llvm`，核对上表。可在独立项目目录按顺序执行 `check main.ku`、`run main.ku`、`build --release main.ku -o app`，再运行所生成的应用。使用外库时一并保留所需的相邻资源目录和目标主机依赖。Node、CPython 由应用环境提供。没有把它们塞进每个普通 Ku 程序。

回退时切回第十七轮原目录 `target/r17/ship17d/ku`，一并切换完整 SDK；如果只临时指定绝对路径，结束测试即可。用户安装、全局环境和正式版本均未切换。Stage1–5 覆盖既有工具，图处理两入口各 20 项，运算与活跃性 224 项。没有完成全语言自举。

## 编辑器

`editors/vscode-ku/src/packageModel.ts` 从已核对的依赖索引显示实际提供者版本、运行环境和目标，跟 Ku 绑定版本分开。`language.ts` 与 `semanticModel.ts` 保留类型参数与嵌套回调、只读参数和等待提示。实际 qrcode 索引显示 8.2，绑定 0.0.0。npm 的 lint、类型检查、编译和测试通过。独立宿主中本轮 CLI 及旧 CLI 均核实身份，诊断、快速编辑、保存撤销、重命名、文件关闭和 SDK 切换通过。菜单另见综合矩阵 R23。

独立试用者按用户资料首次安装 nanoid 6.0.2，看到 22 项导入和两个同名 Call。查阅[库文档](https://github.com/ai/nanoid#api)后尝试通用入口并解码。解释器、离线复跑和 LLVM Release 可执行程序均得到三个不同的 21 位 ID，空标题及无参数退出 1。只证明这批输入和已知入口。桥的参数示例和自然调用仍是实际缺口。使用独立 AI，没有替代人类可用性测试。

## 平台逐项结果

以本机本轮生成的同一份 control IR 为输入。原先误指向随包的 Darwin 链接工具，旧脚本在多目标工具摘要检查时直接拒绝。恢复已锁定的独立多目标链接器 9ca5fa54f8fa 后，再在新目录运行。命令行自身对非本机目标仍返回不支持。`tools/llvm-round8/cross.py` 结合本地外部工具的结果仅代表控制程序和它使用到的运行库子集。

|目标|输入与目标文件|链接|运行、依赖及范围|
|---|---|---|---|
|macOS ARM64|本机检查、LLVM 开发及 Release|PASS|隔离安装与回退、解释器和执行程序均实跑|
|macOS x64|同一 IR 和 runtime.c 经本地 Clang 各生成目标，bef80a9da809、9cada536f053|Mach-O 66b587d9ec14|Rosetta 下输出 6、9、中，与 ARM 对照相同，转译环境值 1。Intel 真机及该平台完整 SDK NOT RUN|
|Linux GNU x64|ELF 3bfa4b7162e6|样本 f6192b9d3830|Blink 用户态模拟退出 0，输出逐字相同。十七个导入符号核查。本轮未在 Linux 宿主安装|
|Windows GNU x64|COFF 6b42169332d0|样本 11fd7799bb1d|真实 Windows 和模拟运行均 NOT RUN|
|Windows MSVC x64|COFF 38c877e69317|未链接|缺 msvcrt、vcruntime、ucrt、kernel32、legacy_stdio_definitions 导入库。未混用 GNU 库。运行 NOT RUN|
|WASM|Cargo 本轮构建，wasm-bindgen 分别导出 Node 与 Web|两个本地模块|Node 14 + 6 + 48 项，隔离 Google Chrome 159.0.8154.113 逐项复跑 68 项。状态、输出、诊断与引擎信息一致，包括预期拒绝。未更新线上 Playground|

`platform15/last18c/cross/platform` 保留目标文件、命令、结果、模拟与转译记录。`wasm5/chrome.json` 是本机回环测试。第一次浏览器试验读取页面时异步结果尚未返回，未计通过。改用运行完成后回传结果核对，期间资源保护两次暂停，故未作速度比较。没有改 SDK、系统目标或日常浏览器配置。
