# 第十七轮 · 六语言实库与对象验收

运行环境为本机 macOS ARM64，独立 HOME、KU_HOME、TMPDIR 和语言依赖缓存，单一构建作业。Node 24.18.0、CPython 3.12.16、Go 1.27.2、Rust 1.99.1。所有源码路径相对本轮工作树，以下收据位于 `target/r17/interopwork/`，保留首次失败。`kit.json` 对照工具链 `RELEASE.json` 另算真实 CLI 与 `libku.rlib` 哈希，每个用例保存原始步骤退出码、输出、锁和构建记录。对已进入执行阶段的样本，要求解释执行和 LLVM 开发构建搬移执行的输出与冻结目标完全一致。对象及 Axios 专项另用 LLVM Release。未修改第三方实现、测试输入、业务预期或资源阈值。

|候选|产品快照|CLI|SDK 库哈希|用途|
|---|---|---|---|---|
|A|`aff6062cf750`|`69aa2be0bb87`|`54c3d4ff9638`|历史回归与冻结陌生库首次尝试|
|B|`16ef43eeb299`|`75e9e60a53bf`|`a8676b2dcd1d`|通用修复后全体独立复测|
|C|`d9d7c77b300b`|`d74ca16741a3`|`20a3133d862d`|平台条件修复后同批复测|
|D|`cff96052ff4f`|`66758767eac8`|`94755be04bf0`|C 声明位置和 Go 标量范围修复后重放|

## 历史库

原有 18 个目标（`tools/ku-interop11/verify.py`）保持不变。C/C++ 用 锁定的文件清单（`tools/ku-interop11/sources.py`），从已校验的 SDK 片段开始，不代表能直接解析任意整仓的构建系统。旧脚本会对 5 个目标写入原有 `ku.interop` 或头配置。为避免把声明误报成自动接入，同一工具链再做 `--consumer` 独立安装，写出相同调用，保留上游原文件，不再提供手工声明和附加头。A 另有空白消费者复验 `rawA`，fmt 尚无实参时完整 AST 导出超过 8 MiB，写入真实调用后才可推断。

|原库与固定操作|预期|A 原条件|B 原条件|C 原条件|D 原条件|D 最少额外信息|
|---|---|---|---|---|---|---|
|C LZ4 压缩上界 4096|4128|通过|通过|通过|通过|自动|
|C zlib 压缩上界 4096|4110|通过|通过|通过|通过|自动|
|C cJSON 版本|1.7.18|通过|通过|通过|通过|声明 borrowed_cstr|
|C++ fmt 模板格式化|Ku 8|通过|通过|通过|通过|自动，先有调用|
|C++ pugixml 加载 XML，取根名|ku|通过|通过|通过|通过|类、析构和字段链声明|
|C++ nlohmann/json 解析数组，取大小|2|通过|通过|通过|通过|方法链声明|
|Rust deunicode 1.6.2|AEther|通过|通过|通过|通过|自动|
|Rust levenshtein 1.0.5|3|通过|通过|通过|通过|自动|
|Rust base64 0.22.1|S3U=|通过|通过|通过|通过|自动|
|Go strcase 0.3.0|ku_check|通过|通过|通过|通过|自动|
|Go gjson 1.18.0|true|通过|通过|通过|通过|自动|
|Go decimal 1.4.0|2.15|通过|通过|通过|通过|自动|
|Python PyYAML 6.0.2|深圳、广州|通过|通过|通过|通过|选 yaml|
|Python openpyxl 3.1.5|第 28 列 AB|通过|通过|通过|通过|选 openpyxl.utils.cell|
|Python python-dateutil 2.9.0.post0|闰日 29|通过|通过|通过|通过|选 dateutil.parser.isoparser|
|JS pretty-bytes 7.1.0|1.34 kB|通过|通过|通过|通过|自动|
|JS compare-versions 6.1.1|−1|通过|通过|通过|通过|自动|
|JS change-case 5.4.4|http-tool-parser|通过|通过|通过|通过|自动|

A、B、C、D 按历史条件各自 18/18（均含声明）。C、D 按最简使用门槛，12 项可自动绑定，3 项选择模块，3 项最小声明，0 项额外包装，0 项原条件失败。Python 和部分动态 JS 仍需要按实际调用格式填写序列或 JSON 数据。`oldA/oldB/oldC` 为 A 的原条件结果，`consA` 为 A 先写调用，`finalOldC/finalOldGoRust/finalOldPyJS` 为 B 原条件，`shipCOldC/shipCOldGoRust/shipCOldPyJS` 和 `shipCConsumer` 为 C 对应结果。`matrix.json`、`matrixB.json`、`matrixC.json` 各自独立汇总。C 的 fmt、pugixml、nlohmann/json 按原声明安装命令所记录最大驻留内存依次 139.11、122.97、151.42 MiB，不代表父子进程的同时总内存。

## 陌生库

公共接入代码先冻结至 `86789b4e`，随后提交 `73462d01` 固定 18 个上游目标（`tools/ku-round17/interop/targets.json`），SHA-256 为 `17e6846f13fb390144870e4596c709068e95c15ab72b24a2a86895c759bdb586`。每语言三项。A 为 `newA/newB/newC` 首次，无手工声明。B 为 `finalNewC/finalNewGoRust/finalNewPyJS`。C 为 `shipCNewC/shipCNewGoRust/shipCNewPyJS`。除具体声明列外，三轮都按冻结目标，不替换库、版本或操作。C/C++ 在安装前即提供消费源码。库原名、版本、提交、输入文件、原生参照片段、Ku 调用和逐项目标详见同一清单。

|库与操作|A 初次|B 无声明|C 无声明|D 无声明|最小声明复验或剩余限制|
|---|---|---|---|---|---|
|C cwalk 绝对路径判断|安装拒绝|安装拒绝|安装拒绝|检查缺成员|D 按原有 cstr 借用声明通过|
|C utf8proc 中字宽度 2|包含的数据文件重复编译|通过|通过|通过|无需声明|
|C tinyexpr 求平方根|安装拒绝|安装拒绝|安装拒绝|安装拒绝|double 加可写 int 指针未映射|
|C++ cpp-base64 编码 Ku|AST 上限|通过|通过|通过|无需声明，上游重载|
|C++ toml++ 解析一个键|AST 上限|AST 上限|AST 上限|AST 上限|声明解析 C 字符串并读取结果大小后通过|
|C++ tinyobjloader 读取三维点|AST 上限|AST 上限|AST 上限|AST 上限|声明解析拒绝经 GetAttrib 读取顶点集合再取长度的链式操作|
|Rust slug 0.1.6 生成 blue-sky|参照审核拒绝|桥构建失败|通过|通过|原 ABI 目标非过程宏|
|Rust urlencoding 2.1.3 编码空格|安装拒绝|通过|通过|通过|Cow 字符串结果|
|Rust itoa 1.0.15 格式化整数|安装拒绝|安装拒绝|安装拒绝|安装拒绝|缺泛型实例方法|
|Go go-humanize 1.0.1 格式化 1024|检查缺 Bytes|检查缺 Bytes|检查缺 Bytes|通过|D 支持有界 uint64 标量|
|Go tidwall/match 1.1.1 匹配文件名|通过|通过|通过|通过|无需声明|
|Go gosimple/slug 1.14.0 标题路径|通过|通过|通过|通过|无需声明|
|Python tomli 2.2.1 解析 TOML|选模块通过|选模块通过|选模块通过|选模块通过|显式 tomli|
|Python colorama 0.4.6 读取 ANSI 红色|选模块通过|选模块通过|选模块通过|选模块通过|显式 colorama.ansi|
|Python XlsxWriter 3.2.3 写含中文 XLSX|安装拒绝|安装拒绝|安装拒绝|安装拒绝|固定版本已撤回，保留失败|
|JS fast-xml-parser 5.2.5 解析字段|通过|通过|通过|通过|构造对象再调用|
|JS fraction.js 5.3.4 计算 2/3|通过|通过|通过|通过|构造对象再调用|
|JS JSZip 3.10.1 异步压缩|通过|通过|通过|通过|独立打开归档检查内容和 CRC|

本轮新增 Python 和 JS 以冻结输出为准，没有运行一套独立的全量静态接口判据。JSZip 两个输出都由 Python 标准库独立核对文件条目、内容与 CRC。C/C++、Rust 和 Go 的上游参照先于 Ku 安装，审核失败时不会启动被拒绝的代码。

A 严格自动 5 项，另有 2 项选模块，不加声明完成 7/18。B 自动 8 项，另 2 项选模块，合计 10/18。C 自动 9 项，另 2 项选模块，合计 11/18。额外 `shipCDecl` 中 toml++ 通过，合计能完成 12/18。它仅写 declarations.json（`tools/ku-round17/interop/declarations.json`）的声明，不写手工包装，不改业务调用、原库或计分列。XlsxWriter 的 [3.2.3 发行元数据](https://pypi.org/pypi/XlsxWriter/3.2.3/json) 标识撤回，原因是 Python 3.6 兼容性标记错误，见 `XlsxWriter-3.2.3.json`。wheel 筛选（`src/interop/python_prepare.py:331`）不放行已撤回版本。不同版本不能冲抵该项。

本轮所有验证都没有把声明型结果归到自动列。C 原历史条件下额外以消费代码先行预设的 fmt、zlib 无声明完成。pugixml 的声明树导出超过 8 MiB，nlohmann/json 的全局探测超过 512 KiB，cJSON 的返回借用无法推断。没有提高输出上限。

额外检查 `shipCDifferentX/xlsxwriter.json` 在相同业务下只把版本改为 3.2.4，安装时得到 发行包 xlsxwriter 3.2.4 的 scripts 布局不受支持（vba_extract.py）。因此即便换到未撤回版本，当前 wheel 安装器仍不能处理这个脚本布局。此结果不计入冻结矩阵。

`shipCExtras` 补验原有 c_record、cpp_vector、go_point、rust_value、py_box、js_box 六个生成式样本，6/6 通过。`shipCSharp` 用 sharp 0.34.3 的原生扩展读取 2 × 3 RGB 红色图像的元数据，按既有脚本（`tools/ku-node10/libraries.py:128`）在解释执行、默认 Release、显式 LLVM Release 各调用 8 次。默认与显式 LLVM 在本候选上为同一后端。两项均不增加实库分母。`finalSummary.json` 核对了各组收据哈希和 C 工具链身份，SDK 列使用 `sdk_library_sha256`，与整包的 `bundle_id` 分开记录。

## D 独立重放

`ship17d` 整包标识为 `87e6197bf100`。前述 A、B、C 的耗时与资源数据均保留原候选身份。D 使用 `shipDOldC/shipDOldGoRust/shipDOldPyJS` 和 `shipDNewC/shipDNewGoRust/shipDNewPyJS`，所有 36 个主项目单独核对 C 与 D 的业务调用、输入和冻结期望。附加的 `shipDConsumer` 与 `shipDDecl` 分别保留旧库无声明、陌生库最小声明。逐项明细见 `matrixD.json` 和 `finalSummaryD.json`。

陌生库 D 自动 10 项，选模块另 2 项，无额外声明共 12/18。两项声明分别为 toml++ 的解析后取大小与 cwalk 的只读借用，合计可完成 14/18。余下 4 项为 tinyexpr、tinyobjloader、itoa 和 XlsxWriter。cwalk 无声明时只有 `CwkPathGetStyle`，所需成员在检查阶段失败。主头第 200 行的 `cwk_path_is_absolute` 通过来源判定并沿用既定的调用期借用声明后，才生成接收只读字符串、可失败并返回布尔值的 CwkPathIsAbsolute 绑定，两端都得到 true。

`shipDGoBoundary/receipt.json` 使用同一个 go-humanize 1.0.1 实库额外检查输入输出。Go 原生对照解析 9 EB 和 10 EB 分别得到 9 × 10¹⁸ 与 10¹⁹。解释与 LLVM 均将 1024 格式化为 `1.0 kB`，拒绝负参数，返回 9 × 10¹⁸，拒绝 10¹⁹ 与非法文本，随后把 1 KiB 解析为 1024。D 的主用例仍只统计以 1024 调用 Bytes 的原始操作，计一次。

D 同时重放 `shipDExtras` 6/6、`shipDSharp` 1/1，`shipDDifferentX` 的 3.2.4 仍因 wheel 中的 scripts 被拒绝。以上均独立计分。D 汇总 `finalSummaryD.json` 共 58 份原始收据摘要，从 `interopwork` 相对定位，清单 SHA-256 前 12 位为 `05b5800d5040`。C 的相对路径和原始结果保持不动。

## 通用修复与边界

- `cff96052` 检查 HeaderSpelling（`src/interop/native/signatures.rs:437`）的宏展开范围和声明名称。C 的布尔类型宏可能来自另一个头，函数标识符仍由主头声明。仅当范围末尾确实落在主头、字节列标识符及边界吻合才采用，不把其他头的函数并入公开导出。
- `c6ea65b0` 为 Go 标量（`src/interop/provider_prepare.py:1425`）生成两侧检查。原来即便 `go doc` 列出参数为 uint64 的 Bytes，它也不会出现在绑定中。现在拒绝负参及 Ku 有符号整数无法表示的结果，沿用原有失败通道。没有将 `uint64` 纳入 JSON 多值或容器。新共享库测试（`tools/ku-round17/interop/test_go_uint64.py`）实际检查负数不增加上游计数、错误和溢出不写结果槽、原有符号整数上下界、分组参数及命名返回，`guard-uint64b.log` 两项通过。

- `03b88f60` 在 source_includes（`src/interop/native/demand.rs:153`）发现本地源文件直接包含另一源文件的候选时，让实际编译器输出生效依赖，排除被包含的重复翻译单元，仍校验和保存源文件。注释和未生效条件不能作为排除证据。对 C++ global_function（`src/interop/native/demand.rs:232`）先读唯一真实拼写，再验证头文件归属、命名空间和调用类型，不能用文件名或样本预期推导结果。
- `dd481cb1` 和 `323f3332` 让有限形式的 Rust 字符串泛型、Cow 结果及同时提供 rlib 与 cdylib 的库进入原构建链。`newB/slug.json` 是参照程序先因审核中止。`fixF/slug.json` 是独立目标审查通过后，旧显式库类型判断失败。两者不能混写为同一安装错误。所有环境仍检查完整锁、来源与路径。只有程序内置目标（`src/interop/providers.rs:82`）和 rustc 宿主完全一致时，才允许平台可达性检查（`src/interop/provider_prepare.py:1123`）按确定性 cfg 排除，未知条件和构建依赖保守保留，再与离线锁定的 Cargo 平台解析交叉核对。`metadiff.json` 中同一锁全量图 14 项含 6 个受限包，macOS ARM64 图 3 项无受限包，WASM 图保留 14 项及 6 个受限包。没有执行未经许可的构建脚本或过程宏。`tools/ku-round17/interop/test_bindings.py` 覆盖不确定边、备用边、主机与目标差异、字符串签名与库类型。
- B 安装 slug 暴露第三个独立问题。文本发现把 WASM 专属的 `slugify_owned` 也当作本机导出，导致桥构建失败。`49209d74` 使用已有且核验通过的平台属性，仅过滤相邻单行外部属性明确关闭的函数。未知条件、活跃条件、`cfg_attr`、无有效主机信息时均保持原规则。仅在原检查已取得可信主机属性时生效，未实现通用 Rust 条件编译前端。`member.json` 是同一原库的声明对照，`test-bindings3.log` 五项通过。C 沿用主业务输入「Blue sky」，调用 Slugify 得到 `blue-sky`。

## Discovery

**接口发现与使用门槛**

独立 AI 只使用已安装项目、可见接口和 CLI 帮助。`../ai17/receipt.txt` 记录 A 组实验。全空的离线 KU_HOME 先收到 E0606，复制同一版本的依赖和桥缓存后，原始代码不变通过 check 和 run。自行构造 XML 读取 `dispatch.station` 得到 Ridge-41，换样本得到 West-93。接口表没有 XMLParser、parse 及参数协议，实际依靠已有知识和 `api_objects.ku` 公开包装推断。验证的是独立编写业务代码，未证明任意库从查找、离线安装到编辑器提示都无需其他资料。

## Axios

使用 check.py（`tools/ku-round17/axios/check.py`）新建空项目，通过 Ku 包管理器从 npm 安装 Axios 1.13.2 原库，核对实际 `ku.npm.lock` 中官方包来源、版本、包 URL 和对应完整性，再从已生成模块离线检查和运行。独立回环源站在每条请求核验 User-Agent 为 `axios/1.13.2`。用户的 Ku 代码直接调用 npm 对象，服务器示例中 Ku 的 HTTP 请求仅连接本机 Promise 宿主，宿主通过真实 Axios 访问测试源站。没有上游私有修改或业务专用包装。

早期 `old-http.log` 的错误发生在收到真实响应后，直接编码含循环引用的完整 Response 失败。`0530ba4a`、`06a7346f` 将对象保留在宿主，只把指定字段或轻量引用交给 Ku。安装逻辑见 write_objects（`src/interop/providers.rs:130`），方法调用保留 receiver（`src/interop/provider_prepare.py:278`）。promise_host.mjs（`src/interop/promise_host.mjs`）与已有 manager 的 Promise 路径共享，绑定私有回环、随机路径、固定方法、单一接收者、最长消息与最多 128 在途。显式 `signal_arg` 指定可注入信号的选项参数位置，-1 禁用。超时或对端断开触发取消，未实际结束的 Promise 继续占名额。服务地址不可公开。

|任务项|输入与断言|
|---|---|
|1–4|默认导出的 `create`，各自 baseURL、350 ms 与 500 ms 超时和 X-Client A/B|
|5–9|GET 查询 `茶&水`，中文 POST JSON 包含 样本数 23，返回 201 与 24，检查 A/B 独立|
|10–14|方法在宿主等 Promise，服务端用 `await Invoke`，客户端 `Child` 保留完整 Response，读 status、data 和 details.name，得到小明|
|15–17|418、回环接受后重置连接、超时，断言三类错误及源站实际断开|
|18–20|取消请求截止 120 ms，源站须在 950 ms 前观察断开，A/B/A 连续请求分别检查，不混用实例|
|21–23|Ku HTTP 处理器的 3 个不同请求在源站屏障同时到达，逐个收到自己数据。错误和取消后同一 Node 进程继续服务|
|24|仅终止测试创建的专用 Node，旧接收者请求必须失败，源站未收到重放，Ku 健康路由仍返回 ready，关闭本次服务|

A、B、C 各自的新安装记录分别在 `axiosShipA`、`axiosShipB`、`shipCcheck` 下的 `receipt.json`，每份都包括 CLI、源文件和离线检查结果。各自锁 SHA-256 前 14 位 `32307c82807c90`，适配器 `68b19481fc6d2e`。C 回环源站共 24 条实际请求记录。两端 350 ms 超时分别于 353.227、350.541 ms 断开，取消接口分别于 120.148、122.342 ms 断开，接收者失效后都返回 500。B 经资源保护暂停时的慢调用观测到 4136.060 ms，不用作性能证据。

D 在 `shipDcheck/receipt.json` 独立保留 24 条回环源站请求，锁文件与适配器摘要均与 C 相同。解释和 LLVM 的两次超时观测为 353.783、350.908 ms，取消分别为 122.471、121.235 ms。每端的三路屏障均通过，取消后请求返回 200，宿主退出后旧接收者请求返回 500。

完整运行入口为 client.ku（`tools/ku-round17/axios/client.ku`）和 server.ku（`tools/ku-round17/axios/server.ku`）。二者均由检查脚本写入一次性消费工程并生成动态地址。操作键、超时和返回投影仍需用户提供。`Close` 能解除接收者引用，测试服务为主动退出，不能据此认为任意业务关闭方法都会自动被调用。

## 对象与性能

objects.py（`tools/ku-round17/axios/objects.py`）验证 Python 与 JS 作用域对象、动态属性、构造、错误路径、显式上下文退出和异步方法。JS 还验证 `00ff117f` 与 `0001ff` 两组非文本字节。先用 `ku i` 安装，再用公开的 `api_objects` 或 `python_objects` 绑定。只读 引用类型 Ref 的有效期是回调本身，`Use` 或 `Child` 返回时清理。`Select` 适用于方法结果只需要部分可序列化字段的情况，`Call` 适用于完整可序列化结果。文件保存、事务提交和业务关闭仍由调用方显式安排。

ipc.py（`tools/ku-round17/axios/ipc.py`）的同一实例连续执行三个窗口，每窗分别做 512 次独立调用、16 次显式有序批量（每批 32）、512 次保留返回对象并读两个字段和 512 次直接投影。getter 有顺序副作用且返回对象包含自引用。每条读取路径每窗求和 134400，两条路径最终 getter 计数 6144，单次与批量函数共计 3072 次调用。下表为每窗耗时中位数，单位 ms。此处分别测量四种操作，不以显式批量替代独立调用。

|装载候选与执行入口|单调用|有序批量|保留对象并读两字段|同次投影|
|---|---:|---:|---:|---:|
|B 解释|18|1|82|23|
|B LLVM|16|1|62|16|
|C 解释|20|1|88|25|
|C LLVM|15|1|66|16|
|D 解释|19|1|89|24|
|D LLVM|16|1|66|18|

`retBobjects,retBipc`、`shipCobjects,shipCipc`、`shipDobjects,shipDipc` 目录内均有 `receipt.json`。不把这一组本地时延外推为服务吞吐量，不能根据三次中位数判断各候选存在稳定回退或提升。

binary.py（`tools/ku-round17/axios/binary.py`）对 0–255 的所有字节循环 16384 次，输入 `Uint8Array`，Node 异步返回视图，Ku 检查完整十六进制输出、字节长度和原始输入相等，驱动再次解码逐字节独立比对。`shipCbinary/receipt.json` 和 `shipDbinary/receipt.json` 记录 C 与 D 的解释与 LLVM 均为 4194304 字节，SHA-256 均为 `2b07811057df887086f06a67edc6ebf911de8b6741156e7a2eb1416a4b8b1b2e`。`binaryShipB` 与 `retBbinary` 的前两次验收脚本分别超出单次文件读、写预算。最终使用 64 KiB 文本种子在 Ku 内倍增七次，回程将 stdout 捕获至测试目录，未提高单次文件预算或拆分被测桥调用。

## 复现

使用独立工作树、可运行的 macOS ARM64 研究工具链和已安装外部工具。运行前将 `KU_PYTHON` 指向带可用动态库及 pip 的 CPython 可执行文件。上游依赖只取公开发行源，原生编译所需 clang、clang++、rustc、cargo、go、node、npm 均需在 PATH 中。测试根目录需新建在 Cargo 项目以外。下列各项均产生独立记录。陌生库和无声明探测含真实拒绝项，脚本会非零退出，逐项看 JSON，拒绝项不得更改预期或当通过。

使用各自隔离的主目录、临时目录和语言缓存，Go 和 Cargo 编译并发均限制为 1。先核对绑定和 Go 无符号整数边界，随后执行历史库原始验证、无声明消费者验证及 sharp 验证。陌生库先对照上游原生实现，再对 toml++、tinyobjloader、cwalk 和 tinyexpr 进行声明复验。最后执行六种语言的配套样例与 Axios 的业务、对象、二进制及进程间通信四组测试。相关工具位于 `tools/ku-round17/interop`、`tools/ku-interop11` 和 `tools/ku-round17/axios`。

实际运行时在工作树同级 `oracle-r17` 暂存有独立 Cargo 根的每个测试，完成后等名转入 `target/r17/interopwork`。因此原始清单中的历史路径只用于来源核查。`qualityC.log` 为本次工具、Rust 扫描器和测试的 Ruff、格式、ty 与 5 项单元检查。

本次执行按语言分组、每组启动前独立资源检查，串行进行。保留 `guard-*.log`，受到内存交换保护暂停的窗口不得作为常规性能结论。开发包不安装到日常目录。调用生成模块的业务工程需要重新执行原有 `ku i` 才能获得新模块，不能把删除锁文件当作升级步骤。不涉及 SQL、数据库迁移、系统服务或者发布配置。
