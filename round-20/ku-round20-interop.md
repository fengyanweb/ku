# 第二十轮 · 六语言接入与业务复核

## 复验范围与计分方式

本轮在 macOS ARM64 上保留两套题。历史 72 项沿用四批原业务。本轮新增 18 项在候选 A 冻结后独立选题，只有 A 的首次尝试计入盲测。B 和 C 已知题目。每项按额外工作最少且解释执行与 LLVM 成品都已完成的路径计一次。单独通过检查、最小调用或一个后端，均不计为完整业务。

下文的历史逐项表来自 B，新增逐项表比较 A、B、C。最终候选 C 的覆盖范围在这里单列。A、B、C 的 CLI 摘要依次为 `fc1f05d55b3c`、`2f153b8e909c`、`f7d5bf59b23e`。C 的产品提交为 `4dca816e8814`，SDK 库摘要为 `e03bc99693bf`。

| 题组与候选 | 双端完成 | AUTO | MODULE | DECLARATION | BRIDGE | WRAPPER | UNSUPPORTED | UPSTREAM |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 历史 B 全组 | 65/72 | 52 | 1 | 11 | 1 | 0 | 6 | 1 |
| 历史最终候选 C 全组 | 65/72 | 52 | 1 | 11 | 1 | 0 | 6 | 1 |
| 新增 A 独立首测 | 18/18 | 9 | 1 | 2 | 1 | 5 | 0 | 0 |
| 新增 B 同题复验 | 18/18 | 11 | 1 | 3 | 0 | 3 | 0 | 0 |
| 新增 C 同题复验 | 18/18 | 11 | 1 | 3 | 0 | 3 | 0 | 0 |

上表按各行列出的范围计分，范围内的环境受阻（ENVIRONMENT）与未执行（NOT RUN）均为 0。最终候选 C 分两批复验全部 72 项，每项采用与 B 对应的实际路径。全组仍为严格普通调用 52 项、含模块选择 53 项、双端完成 65 项。B 和 C 的重复业务只计一次。库规定的业务参数、模块名和业务释放属于上游正常操作。额外声明和手动管理 Ku 对象单列。工具自动生成的绑定不计为手写工作，开发者另写第二语言代码的路径列为 WRAPPER。需要额外指定导入模块才能完成的路径列为 MODULE。

### 动态对象与实例方法

单列 Axios 1.13.2 的普通实例方法。上轮两种工厂写法在检查阶段报 E0001。本轮检查通过，并用独立回环业务验证接收者、未观察的结果、等待中的结果、错误、请求超时后复用和并发。最终候选的解释器和 LLVM 成品各有 11 条真实请求，六组依次 1、2、2、1、2、3 条。每端仅一次超时断开，之后新请求成功。此组不并入 72 项。原请求记录和时延见[性能报告](ku-round20-performance.md)，对象访问与重放边界见 [Q30](ku-round20-questions.md#q30)、[Q34](ku-round20-questions.md#q34)。

### 最终候选的实际覆盖

| 范围 | 已有证据 | C 的状态 |
|---|---|---|
| 历史 C、C++、Python 共 36 项 | B 双端完成 29 项，其中 AUTO 17、MODULE 1、DECLARATION 11。另有 6 项 Ku 未支持、1 项上游撤回 | 复验 36 项和 argparse 的另一条接收者路径。双端完成 29 项，6 项未支持，1 项上游拒绝 |
| 历史 Rust、Go 共 24 项 | B 全部 AUTO。Go decimal 的旧桥接尝试只在 B 保留 | C 按各项已验证的普通写法复验 24 条，全部双端通过 |
| 历史 JavaScript 共 12 项 | B 的 11 项 AUTO、1 项 BRIDGE 共涉及 25 条尝试 | C 已复验 25 条尝试。20 条双端通过，覆盖 12 项业务，另 5 条失败路径均为 JSZip 的普通写法 |
| 新增 18 项 | 首测题单、输入和原生参照均已封存 | C 已实跑 18 项，两端全部完成 |

最终候选 C 复验 86 条历史路径。C、C++、Python 的一组包括 36 项及一条额外路径。复核时核对 B 的输入、C 的 CLI、实际失败阶段及业务结果。每项独立释放本次测试目录。37 条均得到相同结论。该组收据摘要为 `fa508c46d36b`。

Rust、Go、JavaScript 共复验 49 条路径，44 条双端通过，5 条失败。Rust、Go 使用本地依赖缓存副本重新安装，24 项的业务源码、Ku 清单与锁、生成绑定等共 288 个文件与 B 逐字节相同。该组收据汇总摘要为 `84c51773afba`。

JavaScript 在候选 C 使用本地 npm 缓存副本离线安装，复验汇总摘要为 `07f0affefd67`。JSZip 一条普通写法运行失败，一条检查失败，另三条在解释入口完成了有效归档，但 LLVM 构建拒绝其中的挂起或写文件操作。逐条核对原始错误，均与 B 一致。完成原业务的桥接路径另行双端解压并校验。

C 的新增题无声明安装和直接导入各通过 12 项，最小调用与普通完整业务各通过 11 项。另有 1 项需选择子模块、3 项需声明、3 项需手写包装。与 B 比较，18 项的成功路径、调用文件、Ku 锁、最小调用结果和完整业务输出逐项相同。各版本的 LLVM 成品分别核对本次构建摘要。C 的逐项收据汇总摘要为 `47cd22fea685`。

与 A 相比，三项分类有变化。cppcodec 从桥接变为额外声明，strsim 和 evalexpr 从手写包装变为普通调用。18 项业务主体均保持一致，后两项改为直接导入原库。str-replace.c 在 B 和 C 均保留原目录，仍需手写包装。目录隔离对照清除了额外包含路径。两项嵌套目录样本在 A 安装失败，B 和 C 安装成功，移开原目录后仍双端通过。

已核对 B 的 117 条历史尝试及其收据摘要，汇总摘要为 `41b948a74ed6`。B 到 C 共变动 6 个文件，其余 6021 个受版本管理的文件具有相同的路径、模式和对象标识。C、C++、Python 的接入实现摘要未变。共享合并器新增的符号检查针对 JavaScript 镜像。Rust 与 Go 的共享安装脚本有一处等价的条件改写，检查文件名时仅允许函数或类型别名两种互斥前缀。只归一化该判断后，两版完整语法树摘要相同，文件字节变化仍会改变缓存键。24 项原业务逐项固定了调用源码、清单、锁和生成绑定，输入核对记录摘要为 `8a3012a9b734`。

### 原始错误与其他失败

历史子集中，R19 原有的 quick-xml 未知实体、humantime 非法单位、doublestar 非法模式、uuid 非法长度、cron 范围越界和 js-yaml 重复键均在 C 两端保留了原始错误原因。历史交叉核对记录摘要为 `be935ab217bd`。

新增题另有六项原生错误，单独计分，不增加业务完成数。A、B、C 各自的六项都在解释入口与 LLVM 成品中保留了原始原因。A 的 strsim、evalexpr 经过手写包装，错误类型变成字符串。B 和 C 直接调用后分别保留 StrSimError 与 EvalexprError。其余四项覆盖 Go 版本解析失败、Python 非法版本和 JSON 位置错误、JavaScript 非法金额。tinyxml2 的返回码和行号属于库的业务结果。json.h 包装自行约定的 −1 不计作原始错误传播。安装失败、导入或检查诊断、LLVM 构建失败另列于对应样本。

## 历史四批业务

macOS ARM64，产品提交 `c6a4e66dd838`，CLI `2f153b8e909c`，SDK 库 `7bc8c74bd54d`。**严格普通调用 52/72，含模块选择的普通调用 53/72，所有方式合计双端完成 65/72。** 同一项有多个成功入口时只取经验证且额外要求最少的一项。分类互斥，第一列完成数涵盖所有成功方式。

| 语言或批次 | 完成 | AUTO | MODULE | DECLARATION | BRIDGE | WRAPPER | UNSUPPORTED | UPSTREAM | ENVIRONMENT | NOT RUN |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| R11 | 18/18 | 15 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 |
| R17 | 17/18 | 11 | 1 | 4 | 1 | 0 | 0 | 1 | 0 | 0 |
| R18 | 15/18 | 14 | 0 | 1 | 0 | 0 | 3 | 0 | 0 | 0 |
| R19 | 15/18 | 12 | 0 | 3 | 0 | 0 | 3 | 0 | 0 | 0 |
| C | 9/12 | 3 | 0 | 6 | 0 | 0 | 3 | 0 | 0 | 0 |
| C++ | 9/12 | 4 | 0 | 5 | 0 | 0 | 3 | 0 | 0 | 0 |
| Rust | 12/12 | 12 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Go | 12/12 | 12 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Python | 11/12 | 10 | 1 | 0 | 0 | 0 | 0 | 1 | 0 | 0 |
| JavaScript | 12/12 | 11 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 |
| 总计 | 65/72 | 52 | 1 | 11 | 1 | 0 | 6 | 1 | 0 | 0 |

第十九轮最终候选的原 54 项为 AUTO 31、DECLARATION 8、BRIDGE 10、UNSUPPORTED 4、UPSTREAM 1。该轮新增 18 项首次独立测试自动安装 13 项、导入 11 项、最小调用 8 项、普通业务 6 项。该轮修复后同题复验为安装 13 项、导入 13 项、最小调用 9 项、普通业务 9 项、另补声明 2 项，当时未逐项构建 LLVM。两组合计的历史基线为 AUTO 40、DECLARATION 10、BRIDGE 10、UNSUPPORTED 11、UPSTREAM 1。历史首两批缺少统一格式的最初盲测拆分，不能还原 72 项的首次独立总分。

本轮是已知题目的复验。第十九轮的 18 项中，本次原普通入口安装 15 项、导入 15 项、最小调用 13 项、解释入口完整业务 12 项。复用安装和锁文件进行独立 LLVM 构建，原普通入口实际生成并运行成品 12 项。未能安装时未构建，安装成功而在检查阶段失败的项目也另试了 LLVM 构建。声明、补充探针和改写业务均分别核对，只有完成同一冻结业务的入口才计入总数。

与上轮最终分类相比，以下项目发生变化。

- BRIDGE → AUTO 共 8 项，pretty-bytes、PyYAML、openpyxl、python-dateutil、shopspring/decimal、colorama、fast-xml-parser、fraction.js。
- BRIDGE → MODULE 共 1 项，tomli。
- UNSUPPORTED → AUTO 共 4 项，html-escape、humantime、robfig/cron/v3、tabulate。
- UNSUPPORTED → DECLARATION 共 1 项，kokke/tiny-regex-c。

AUTO 要求自动安装并以普通 Ku 语法调用。MODULE 只额外指定模块。DECLARATION 需开发者声明签名、投影或资源约定。BRIDGE 仍需显式桥接或 Ku 句柄操作。WRAPPER 表示手写第二语言包装。UNSUPPORTED 只表示已尝试路径未完成，UPSTREAM 表示有独立上游故障依据，ENVIRONMENT 表示执行环境受阻，NOT RUN 表示未检验。库自身规定的参数、关闭操作和编译器生成的绑定均不计作手写适配。

表中“直接尝试”列普通写法及补测状态。十个旧桥接项目另开普通调用工程，原桥接路径仍保留。仍走编码参数接口的安装尝试不算普通调用。对原来显式传递对象并关闭的 C++ 程序，先保留无声明时的原调用诊断，再列本轮局部接收者的结果。后 18 项另列安装、导入、最小调用和完整业务，用“—”表示相应步骤未运行。双端要求解释执行和 LLVM 成品均符合原参照，检查失败后的未运行阶段不算通过。证据列列出选定项目的批次、键和原始收据 SHA-256 前十位，失败项指向普通尝试。

#### 历史首批 18 项

| 语言 | 上游及版本或提交 | 冻结业务 | 上轮最终 | 直接尝试 | 本轮最终 | 关键值或限制 | 证据 |
|---|---|---|---|---|---|---|---|
| JavaScript | pretty-bytes 7.1.0 | 1337 字节转可读容量，8 次 | BRIDGE | 双端通过 | AUTO | 1.34 kB，共 8 次 | `ordinaryB/base/pretty-bytes · 1e1d8319a7` |
| JavaScript | compare-versions 6.1.1 | 比较 1.2.3 和 1.10.0，8 次 | AUTO | 双端通过 | AUTO | −1，共 8 次 | `ordinary/compare-versions · 9f5ff70c45` |
| JavaScript | change-case 5.4.4 | HTTP tool Parser 转短横线命名，8 次 | AUTO | 双端通过 | AUTO | http-tool-parser，共 8 次 | `ordinary/change-case · e18a715304` |
| Python | PyYAML 6.0.2 | 读取 cities 的深圳、广州 | BRIDGE | 双端通过 | AUTO | 按顺序取得深圳、广州 | `ordinaryB/base/yaml · 20374dddd5` |
| Python | openpyxl 3.1.5 | 列号 28 转 Excel 列标 | BRIDGE | 双端通过 | AUTO | 列标 AB | `ordinaryB/base/sheet · 753feeb590` |
| Python | python-dateutil 2.9.0.post0 | 解析 2024-02-29 并取日期中的日 | BRIDGE | 双端通过 | AUTO | 闰日的日为 29 | `ordinaryB/base/calendar · 1da4b00ac1` |
| Go | github.com/iancoleman/strcase v0.3.0 | KuCheck 转蛇形命名 | AUTO | 双端通过 | AUTO | ku_check | `old/snake · 19fd27a7b4` |
| Go | github.com/tidwall/gjson v1.18.0 | 检查 [1,2] 的 JSON 合法性 | AUTO | 双端通过 | AUTO | 数组合法，返回 true | `old/gjson · 4baf0bb26f` |
| Go | github.com/shopspring/decimal v1.4.0 | 解析 2.15 并还原十进制文本 | BRIDGE | 双端通过 | AUTO | 2.15 原样返回，接收者自动清理 | `ordinaryB/base/decimal · e64ad51017` |
| Rust | deunicode 1.6.2 | 转写 Æther | AUTO | 双端通过 | AUTO | AEther | `old/ascii · c6d5765c9e` |
| Rust | levenshtein 1.0.5 | 计算 kitten 和 sitting 的编辑距离 | AUTO | 双端通过 | AUTO | 距离 3 | `old/dist · 61ea5f87fd` |
| Rust | base64 0.22.1 | 将 Ku 编码为 Base64 | AUTO | 双端通过 | AUTO | 编码 S3U= | `old/base · 5ea91788f2` |
| C | lz4/lz4 ebb370ca83af | 计算 4096 字节的压缩上界 | AUTO | 双端通过 | AUTO | 上界 4128 | `old/lz · 9a9be6e814` |
| C | madler/zlib 51b7f2abdade | 计算 4096 字节的压缩上界 | AUTO | 双端通过 | AUTO | 上界 4110，撤去旧声明 | `consumer/zlib · 011b444eb3` |
| C | DaveGamble/cJSON acc76239bee0 | 读取 cJSON 版本 | DECLARATION | 安装失败 | DECLARATION | 1.7.18，声明返回值是借用文本，6 行 | `old/jsonc · 748a8b8c8f` |
| C++ | zeux/pugixml db78afc2b7d8 | 载入 `<ku/>` 并读取根元素名 | DECLARATION | 安装失败，接收者安装失败 | DECLARATION | 根名 ku，须声明文档类及元素名投影，自动清理，9 行 | `scopedB/declared/pugi · 72df67387f` |
| C++ | fmtlib/fmt 123913715afe | 将 8 格式化到 Ku {} | AUTO | 双端通过 | AUTO | Ku 8，撤去旧声明 | `consumer/fmt · 0d20cd7bdf` |
| C++ | nlohmann/json 9cca280a4d0c | 解析 [1,2] 并读取长度 | DECLARATION | 安装失败 | DECLARATION | 长度 2，声明解析及长度投影，4 行 | `old/jsoncpp · 8f2bd2b19c` |

#### 第十七轮 18 项

| 语言 | 上游及版本或提交 | 冻结业务 | 上轮最终 | 直接尝试 | 本轮最终 | 关键值或限制 | 证据 |
|---|---|---|---|---|---|---|---|
| C | likle/cwalk f45a23a13abf | 识别绝对路径 /docs/file.ku | DECLARATION | 检查失败 E0001 | DECLARATION | true，须声明只读字符串借用，6 行 | `decl/cwalk · 30897e4956` |
| C | JuliaStrings/utf8proc a1b99daa2a33 | 读取字符中的宽度 | AUTO | 双端通过 | AUTO | 字符宽度 2 | `new/utf8proc · 5d050b715d` |
| C | codeplea/tinyexpr d210ffcdc3cf | 计算 sqrt(81) | DECLARATION | 安装失败 | DECLARATION | 结果 9，声明浮点结果与错误槽，7 行 | `decl/tinyexpr · 78420895ec` |
| C++ | ReneNyffenegger/cpp-base64 951de609dbe2 | 将 Ku 编码为 Base64 | AUTO | 双端通过 | AUTO | 编码 S3U= | `new/cppbase64 · 7f35924113` |
| C++ | marzer/tomlplusplus 30172438cee6 | 解析 k = 42 后读取条目数 | DECLARATION | 安装失败 | DECLARATION | 条目数 1，声明解析及长度投影，4 行 | `decl/tomlplus · 395ecf128a` |
| C++ | tinyobjloader/tinyobjloader 2945a967c530 | 解析顶点 v 1 2 3 并读坐标标量数 | DECLARATION | 安装失败，接收者检查失败 E0001 | DECLARATION | 坐标标量 3，声明类、方法与顶点数组长度投影，自动清理，9 行 | `scopedB/declared/tinyobj · 8160ff26a2` |
| Rust | slug 0.1.6 | Blue sky 生成 slug | AUTO | 双端通过 | AUTO | blue-sky | `new/slug · 742745a35d` |
| Rust | urlencoding 2.1.3 | a b 做 URL 编码 | AUTO | 双端通过 | AUTO | a%20b | `new/percent · 3e38f2f38d` |
| Rust | itoa 1.0.15 | 格式化 12345 | AUTO | 双端通过 | AUTO | 文本 12345 | `new/itoa · b9e3ffa5b8` |
| Go | github.com/dustin/go-humanize v1.0.1 | 格式化 1024 字节 | AUTO | 双端通过 | AUTO | 1.0 kB | `new/humanize · dc32ddfa0a` |
| Go | github.com/tidwall/match v1.1.1 | Ku.ku 匹配 *.ku | AUTO | 双端通过 | AUTO | 命中，返回 true | `new/glob · ae5b727455` |
| Go | github.com/gosimple/slug v1.14.0 | Hello World! 生成 slug | AUTO | 双端通过 | AUTO | hello-world | `new/goslug · d931d37b71` |
| Python | tomli 2.2.1 | 解析 k = 42 | BRIDGE | 无可调入口 | MODULE | 键 k 的整数为 42，选 tomli | `ordinaryB/module/tomli · 16c93c8dba` |
| Python | colorama 0.4.6 | 读取 AnsiFore 的 RED | BRIDGE | 双端通过 | AUTO | 核对 ESC 加 [31m 的转义序列 | `ordinaryB/base/colorama · cf95edb1f9` |
| Python | XlsxWriter 3.2.3 | 工作表 data 的 A1 写入你好并关闭，独立核对工作簿 | UPSTREAM | 安装失败，指定模块 | UPSTREAM | 冻结的 3.2.3 已撤回，安装未取得可用 wheel，未写工作簿 | `new/xlsxwriter · 53e6c9f3b1` |
| JavaScript | fast-xml-parser 5.2.5 | 解析 `<x>8</x>` 并取整数 | BRIDGE | 双端通过 | AUTO | 取到整数 8 | `ordinaryB/base/xml · d060c8fb00` |
| JavaScript | fraction.js 5.3.4 | 1/2 加 1/6 后输出分数 | BRIDGE | 双端通过 | AUTO | 约分为 2/3 | `ordinaryB/base/fraction · 3890b5c41f` |
| JavaScript | jszip 3.10.1 | 创建 hello.txt，内容你好，生成 uint8array 并核对两份 ZIP | BRIDGE | 首试 E0001，逐字节初试 E0101，后续见下文 | BRIDGE | 解释器和 LLVM 生成的归档分别解压，核对文件名、内容及校验码，使用旧接口 | `new/zip · f02305c42a` |

#### 第十八轮 18 项

| 语言 | 上游及版本或提交 | 冻结业务 | 上轮最终 | 直接尝试 | 本轮最终 | 关键值或限制 | 证据 |
|---|---|---|---|---|---|---|---|
| C | benhoyt/inih r63 | 回调提取 INI 的 http.host | UNSUPPORTED | 安装失败 | UNSUPPORTED | 上游得到 localhost，未生成带上下文的回调入口 | `novel/inih · eff0d401cd` |
| C | zserge/jsmn v1.1.0 | 计算含嵌套数组的 JSON 令牌数 | UNSUPPORTED | 安装失败 | UNSUPPORTED | 上游结果 5，解析器状态和可写令牌数组未接通 | `novel/jsmn · 542a7a7164` |
| C | jwerle/b64.c 0.1.0 | 将 Ku! 编码为 Base64 并释放结果 | DECLARATION | 安装失败 | DECLARATION | S3Uh，须指定缓冲区关系及配套释放函数，9 行 | `decl-novel/b64 · 6efe8746fc` |
| C++ | gulrak/filesystem v1.5.16 | 判断当前目录是否为目录 | AUTO | 双端通过 | AUTO | 当前路径是目录，返回 true | `novel/fs · cf02f42a28` |
| C++ | p-ranav/argparse v3.2 | 解析 --tag guest 并读取选项值 | UNSUPPORTED | 安装失败，接收者检查失败 E0001 | UNSUPPORTED | 上游得到 guest，参数数组、注册选项及模板取值组合未完成 | `novel/argparse · 696bde2cab` |
| C++ | yhirose/cpp-httplib v0.73.0 | 对 Ku a/b 做 URI 分量编码 | AUTO | 双端通过 | AUTO | Ku%20a%2Fb | `novel/http · e2ca3c2ae3` |
| Rust | html-escape 0.2.13 | 转义 `<b>Ku & JS</b>` | UNSUPPORTED | 双端通过 | AUTO | 识别 ?Sized 与 AsRef 的约束顺序，按原参照核对尖括号和 & 的转义 | `novel/html · 45949b151a` |
| Rust | bytesize 1.3.0 | 格式化 1024 字节 | AUTO | 双端通过 | AUTO | 1.0 KB | `novel/bytesize · 7acf0add45` |
| Rust | bytecount 0.6.9 | 统计 Ku 换行文本中的 LF | AUTO | 双端通过 | AUTO | 计数 2 | `novel/bytecount · 61a332d0ae` |
| Go | github.com/mattn/go-runewidth v0.0.16 | 计算 Ku中文 的显示宽度 | AUTO | 双端通过 | AUTO | 显示宽度 6 | `novel/width · 329487e593` |
| Go | github.com/tidwall/sjson v1.2.5 | 将 age 从 18 改为 19 | AUTO | 双端通过 | AUTO | age 为 19 | `novel/sjson · 0c1bcea2a7` |
| Go | github.com/mattn/go-shellwords v1.0.12 | 保留引号内空格并拆分参数 | AUTO | 双端通过 | AUTO | ku 和 hello world 保持两个参数，按序列化文本核对 | `novel/shellwords · 2f557d5786` |
| Python | qrcode 8.2 | 生成 Ku 文档 2026 二维码，核对全部矩阵单元 | AUTO | 双端通过 | AUTO | 矩阵 29×29、232 个深色单元，另核对全部单元摘要 | `direct/qrcode · 3d2c96d7b5` |
| Python | pypdf 5.7.0 | 写入并重开标题为 Ku 月报、320×240 的单页 PDF | AUTO | 双端通过 | AUTO | 标题、页数和页面尺寸均相同 | `direct/pypdf · 3d2c96d7b5` |
| Python | tomlkit 0.13.3 | 解析订单嵌套对象、中文和数量 | AUTO | 双端通过 | AUTO | 商品为茶，数量数组 3、8 | `direct/tomlkit · 3d2c96d7b5` |
| JavaScript | papaparse 5.5.3 | 按表头解析含逗号、换行和整数的 CSV | AUTO | 双端通过 | AUTO | 含逗号和换行的两条名称正确，整数 3、7 | `direct/papaparse · 3d2c96d7b5` |
| JavaScript | decimal.js 10.6.0 | (0.1 + 0.2) × 100 并保留两位小数 | AUTO | 双端通过 | AUTO | 保留两位得到 30.00 | `direct/decimal.js · 3d2c96d7b5` |
| JavaScript | delay 6.0.0 | 等待 15ms 的 Promise 并核对返回字符串 | AUTO | 双端通过 | AUTO | 等待完成后返回“到达” | `direct/delay · 3d2c96d7b5` |

#### 第十九轮 18 项

| 语言 | 上游及版本或提交 | 冻结业务 | 上轮最终 | 安装 / 导入 / 最小 / 业务 | 本轮最终 | 关键值或限制 | 证据 |
|---|---|---|---|---|---|---|---|
| C | sheredom/utf8.h a6cd7d4329e9 | 按字符数与忽略大小写比较多语用户名，覆盖单字节、重音与 CJK | DECLARATION | 过 / 过 / 败 / 检查失败 E0001 | DECLARATION | 计数及比较依次 3、0、6、0、3、−1，须声明只读输入借用，7 行 | `declared/utf8 · 88c0ddead2` |
| C | kgabis/parson ec53fb6528b4 | 解析订单嵌套对象和商品数组，按行取数并释放，错误 JSON | UNSUPPORTED | 过 / 过 / 败 / 检查失败 E0001 | UNSUPPORTED | 上游取得 D7、2、东及预期空值，Ku 未导出 JsonParseString，根所有权与子对象借用链未接通 | `auto/parson · 88c0ddead2` |
| C | kokke/tiny-regex-c f2632c6d9ed2 | 从运单记录提取编号偏移和长度，缺号记录 | UNSUPPORTED | 败 / — / — / — | DECLARATION | 5、7、0、5、−1，显式声明字符串借用及末尾 int 输出，7 行 | `int_out/regex · b170f01e86` |
| C++ | d99kris/rapidcsv 68f57cc6c83d | 解析含逗号的报价 CSV，取行列、文本和整数，越界 | DECLARATION | 败 / — / — / —，基础声明未通 | DECLARATION | 两行两列，茶、绿间有逗号，单价 32，越界保留 vector，须声明成员模板，11 行 | `extended/rapidcsv · d9f400a983` |
| C++ | kainjow/Mustache c66fdd87f01f | 通知模板循环商品，检查转义、非法模板 | UNSUPPORTED | 过 / 过 / 过 / 检查失败 E0301 | UNSUPPORTED | IsValid 可以调用，完整程序在 Render 处报 E0301，嵌套数据和坏模板未通 | `auto/mustache · d9f400a983` |
| C++ | jarro2783/cxxopts 4bf61f08697b | 解析批量导入文件、行数与预演开关，拒绝未知参数 | UNSUPPORTED | 败 / — / — / — | UNSUPPORTED | 单独构造和 Help 可用，带原选项链及数组的完整程序无已验证调用，未知参数错误未运行 | `auto/cxxopts · d9f400a983` |
| Rust | textwrap 0.16.2 | 按小票宽度折行，保留段落及中文 | AUTO | 过 / 过 / 过 / 双端通过 | AUTO | 逐行匹配 7 行，含中文及独立段落 | `auto/textwrap · a056207185` |
| Rust | quick-xml 0.37.5 | 发票 XML 文本转义、还原、未知实体错误 | AUTO | 过 / 过 / 过 / 双端通过 | AUTO | 文本往返，未知实体 invented 及位置 1..9 保留 | `auto/quickxml · a056207185` |
| Rust | humantime 2.2.0 | 配送时限解析为秒和毫秒，校验非法单位 | UNSUPPORTED | 过 / 过 / 过 / 双端通过 | AUTO | 4800 秒加 250 毫秒，保留非法单位 boxes 和支持列表 | `auto/humantime · a056207185` |
| Go | github.com/bmatcuk/doublestar/v4 v4.8.1 | 筛选多级目录的日结报表，排除其他文件，校验错误模式 | AUTO | 过 / 过 / 过 / 双端通过 | AUTO | 两次命中、两次不命中，保留模式语法错误 | `auto/doublestar · 493ce157c2` |
| Go | github.com/google/uuid v1.6.0 | 批量规范化大写和紧凑格式的订单 ID，处理非法 ID | AUTO | 过 / 过 / 过 / 双端通过 | AUTO | 两条 ID 规范化，非法输入保留实际长度 6 | `auto/uuid · 493ce157c2` |
| Go | github.com/robfig/cron/v3 v3.0.1 | 按工作日结算时间，从周五 UTC 推算下两次结算，非法规则 | UNSUPPORTED | 过 / 过 / 过 / 双端通过 | AUTO | UTC 3 月 4 日和 5 日 10 时 30 分，保留 80 超过 59 的错误 | `auto/cron · 493ce157c2` |
| Python | xmltodict 0.14.2 | 解析含属性和多条商品的 XML 订单，选择第二条 SKU，验证缺失标签 | AUTO | 过 / 过 / 过 / 双端通过 | AUTO | D8、蓝、4，坏 XML 保留 ExpatError 和第 1 行第 15 列 | `auto/xmltodict · 0e86399c69` |
| Python | tabulate 0.9.0 | 批量明细渲染表格，标题、缺失值、对齐 | UNSUPPORTED | 过 / 过 / 过 / 双端通过 | AUTO | 原异构数组、空值替代和右对齐逐字节核对 | `auto/tabulate · 0e86399c69` |
| Python | tinydb 4.8.2 | 本地 JSON 存储新增、更改、关闭与重开，按 ID 查、缺项 | AUTO | 过 / 过 / 过 / 双端通过 | AUTO | 关闭、重开和缺项均核对，另比较持久化 JSON | `auto/tinydb · 0e86399c69` |
| JavaScript | marked 15.0.12 | 异步 Markdown 公告渲染，标题、加粗和列表 | AUTO | 过 / 过 / 过 / 双端通过 | AUTO | 核对标题、加粗和两行列表生成的 HTML | `auto/marked · f2919d1b8e` |
| JavaScript | dayjs 1.11.13 | 闰年和普通年月底续期，保留原日期和非法日期检查 | AUTO | 过 / 过 / 过 / 双端通过 | AUTO | 闰年 2 月 29 日、原 1 月 31 日、平年 2 月 28 日及无效日期 | `auto/dayjs · f2919d1b8e` |
| JavaScript | js-yaml 4.1.1 | 仓库多层 YAML 配置，序列布尔值及重复键错误 | AUTO | 过 / 过 / 过 / 双端通过 | AUTO | 重庆、false、true，重复键保留 YAMLException 及位置 2:1 | `auto/jsyaml · f2919d1b8e` |

#### 对照方法和证据边界

- 前 48 项核对冻结版本、业务、可用输入摘要、原生参照或冻结期望，检查通过后运行解释入口，再迁移并执行 LLVM 程序。原有声明和旧桥接路径保留。十项普通补测在普通业务通过后，再以同版本原语言调用核对值，JSON 旧协议的引号和封装不当作业务数据。旧输入中原生参照未重跑的项目仍以冻结期望为据。
- 第十八轮另外 6 项核对冻结输入、原生参照、普通入口和旧接口的输出，LLVM 在原项目执行。二维码比较全部单元摘要，PDF 重新打开验证，数值和文本按原题口径核对。
- 第十九轮 18 项对照首次冻结的原生输出，遇到预期异常须核对原因，XML 和 YAML 另要求原异常名称。TinyDB 比较两端重开后的存储内容。补充的 tiny-regex-c 在相同源文件与相同 Ku 业务上增添声明，再运行解释入口和两个 LLVM 成品。tabulate 原异构列表可直接作动态调用实参，另行把它赋给普通 Ku 数组仍报 E0301。其他探针、换输入、不同方法、不同版本及辅助语言的单独验算均未占用名额。
- XlsxWriter 3.2.3 的 [PyPI 发行元数据](https://pypi.org/pypi/XlsxWriter/3.2.3/json) 历史存档摘要为 `a52ec0babc9d`，wheel 和源码包均被撤回，原因是 Python 3.6 兼容性标记有误。此次两次安装均未取得可用 wheel，其他版本的工作簿结果未计入这项。C++ 的最小模板程序和完整业务计分独立，摆脱工具输出上限不能直接记作原题通过。
- 证据中的 old、consumer、new、decl、novel、decl-novel 和 ordinary 对应历史复验批次。direct 和 six 各为一个合并收据，依业务键取行。auto、declared、extended 和 diagnostic 依语言取 LLVM 对照收据。int_out 是独立的原题声明收据。其余标识来自本轮隔离的同题尝试。

#### 保留失败和补测结果

- tomli 的各条路径为 `new · d202cc1ded` 双端通过，`ordinary · 8dfd5c3660` 无可调入口，`ordinaryB/base · 64bc062088` 无可调入口，`ordinaryB/module · 16c93c8dba` 双端通过。
- pugixml 的各条路径为 `old · bff88b4cb8` 双端通过，`consumer · e8ab15ceff` 安装失败，`scopedB/automatic · 81da1c5a9a` 安装失败，`scopedB/declared · 72df67387f` 双端通过。
- tinyobjloader 的各条路径为 `new · 9192da988e` 安装失败，`decl · 9fb477deb9` 双端通过，`scopedB/automatic · 726d5419b6` 检查失败 E0001，`scopedB/declared · 8160ff26a2` 双端通过。
- argparse 的各条路径为 `novel · 696bde2cab` 安装失败，`scopedB/automatic · 92e5770f15` 检查失败 E0001。
- JSZip 的各条路径为 `new · f02305c42a` 双端通过，`ordinaryB/base · 20fe42775b` 运行失败 E0001，方法不可调用，`ordinaryB/hexloop · f4b8dcab0c` 检查失败 E0101，循环被解析为结构体字面量，`zipB/hexloop · ccaa709b6a` 构建失败，解释成功，LLVM 构建被拒，`zipC/hexloop · 27968a19f1` 构建失败，解释成功，LLVM 构建被拒，`zipD/hexloop · 401aa3f5aa` 构建失败，解释成功，LLVM 构建被拒。

JSZip 的原题明确要求生成 uint8array、在 Ku 中保存 `archive.hex` 并返回 `saved`。前两次普通调用分别遇到方法不可调用和循环语法诊断。修正后，逐字节提取、一次 join 读取以及将保存文件抽成同步函数三种写法都在解释器生成了正确的归档，三个文件摘要依次为 `b868e54d1d`、`081884bd60`、`c9a3cdfb32`。解压均得到唯一条目 `hello.txt`，内容为“你好”，CRC 正确。LLVM 直接写文件时报告不支持的挂起或清理，改用同步函数后报告 `k_io_write` 需要经验证的工作线程。该差距归于 Ku。只有原桥接入口双端完成了文件要求。

## 独立选题及复验

候选 A 冻结在 `11bd3cae`，CLI `fc1f05d55b3c`。独立执行者在选题前没有接触产品实现、内部测试、模板或现成绑定。每个生态选 3 个库，预先封存版本、输入和业务，题单摘要 `883e76f6977a`。只查阅普通 Ku 开发文档和上游公开说明，使用正常命令、编译输出及诊断，另以原语言程序产生参照。原始命令、失败、调用源码和结果在首测结束后封存，884 项文件清单摘要 `085e39968709`。其后执行者才转入源码调查和通用修复。候选 B、C 的 CLI 摘要分别为 `2f153b8e909c`、`f7d5bf59b23e`。两次复验均在知题后执行，A 的首次结果全部保留。

独立执行者可借助声明、模块选择或手写适配完成全部原题。只允许严格普通入口时，A 为 9/18，B 和 C 均为 11/18。各通过路径先运行最小调用。完整业务在解释入口和 LLVM 成品上分别运行，核对成品摘要和原生输出。六项原生异常另比对原因。

| 批次 | 无声明安装 | 导入通过 | 最小调用 | 普通完整业务 AUTO | MODULE | DECLARATION | BRIDGE | WRAPPER | 业务完成 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| A 独立首测 | 11 | 0，纠正后 11 | 9 | 9 | 1 | 2 | 1 | 5 | 18 |
| B 同题复验 | 12 | 12 | 11 | 11 | 1 | 3 | 0 | 3 | 18 |
| C 同题复验 | 12 | 12 | 11 | 11 | 1 | 3 | 0 | 3 | 18 |

表中每项依次记录无声明安装、纯导入、最小调用、完整业务。A 中 11 次纯导入因探针使用了未调用的别名，均报 E0603，依提示换成以下划线开头的别名后通过。其余 7 项在无声明安装失败后没有继续该路径，记“—”。额外操作后另跑的完整成绩在分类列。B 和 C 直接使用纠正后的探针。逐项核对表明，两次复验的各阶段退出状态、选择的调用方式和实际业务输出相同，逐项表合列。

| 语言 | 库及版本或提交 | 原题 | A 直接尝试 | A 分类 | B、C 直接尝试 | B、C 分类 | 诊断、工作量及关键核对 |
|---|---|---|---|---|---|---|---|
| C | clibs/wildcardcmp 220bf04f6d84 | 报表导入文件名筛选和扩展名拒绝 | 败 / — / — / — | DECLARATION | 败 / — / — / — | DECLARATION | 无直接导出。6 行描述符声明 2 个字符串借用，筛选结果 1、0、1 |
| C | jwerle/str-replace.c 56962c25b498 | 批量更新货架标签与保留未命中记录 | 败 / — / — / — | WRAPPER | 败 / — / — / — | WRAPPER | 无直接导出。A 嵌套源目录缺失，平铺并加包含路径后通过。B 和 C 保持原目录，仍需 10 行声明和 18 行 C 头与实现。替换后未命中项不变 |
| C | sheredom/json.h fd83649878c5 | 按导入清单返回数组条数及格式错误 | 败 / — / — / — | WRAPPER | 败 / — / — / — | WRAPPER | 无直接导出。6 行声明和 12 行 C 头与实现负责数组长度与释放。坏 JSON 的 −1 来自包装约定 |
| C++ | leethomason/tinyxml2 10.0.0 | 验证订单 XML 结构与错误行号 | 败 / — / — / — | DECLARATION | 败 / — / — / — | DECLARATION | 未找到可验证调用。9 行声明选择类和方法，坏 XML 返回上游 14 和第 2 行 |
| C++ | tplgy/cppcodec v0.2 | 导出物料编码 UTF-8 十六进制 | 败 / — / — / — | BRIDGE | 败 / — / — / — | DECLARATION | 顶层无头文件。A 另补一行转发头和包含路径。B 和 C 只需 4 行声明，核对中文和空字符串编码 |
| C++ | dropbox/json11 2df9473fb360 | 导出快递标签 JSON 对象，保留中文引号和换行 | 败 / — / — / — | WRAPPER | 败 / — / — / — | WRAPPER | 三次自动发现均超 8 MiB。6 行声明和 8 行 C++ 头与实现，核对引号和换行转义 |
| Rust | strsim 0.11.1 | 同长单号录入差异和长度错误 | 过 / 败→过 / 败 / 败 | WRAPPER | 过 / 过 / 过 / 过 | AUTO | A 无 Hamming 导出，用显式 Result 的 Rust 包装。B 和 C 直接调用，长度不符保留 StrSimError |
| Rust | unicode-normalization 0.1.24 | 识别姓名和兼容字符的 NFC NFKC 合规性 | 过 / 败→过 / 过 / 过 | AUTO | 过 / 过 / 过 / 过 | AUTO | 核对 NFC、NFKC 等价性和差异 |
| Rust | evalexpr 11.3.1 | 整数计价表达式批处理含无法计算项 | 败 / — / — / — | WRAPPER | 过 / 过 / 过 / 过 | AUTO | A 未找到支持签名，用显式 Result 的 Rust 包装。B 和 C 直接调用，保留 EvalexprError 及未绑定标识符 |
| Go | github.com/jinzhu/inflection v1.0.0 | 生成库存资源表名并还原单数 | 过 / 败→过 / 过 / 过 | AUTO | 过 / 过 / 过 / 过 | AUTO | 单复数往返，含不规则词及不变词 |
| Go | github.com/hashicorp/go-version v1.7.0 | 版本归一化并从预发行版拆出渠道和构建号 | 过 / 败→过 / 过 / 过 | AUTO | 过 / 过 / 过 / 过 | AUTO | 保留预发布标识、构建标识和坏版本的 Go 错误类型及原因 |
| Go | github.com/asaskevich/govalidator v0.0.0-20230301143203-a9d515a09cc2 | 导入联系邮箱和网络地址格式检查 | 过 / 败→过 / 过 / 过 | AUTO | 过 / 过 / 过 / 过 | AUTO | 核对有效和非法邮件、IPv4 |
| Python | markdown2 2.5.3 | 把促销标题、强调和选项列表转换为 HTML | 过 / 败→过 / 过 / 过 | AUTO | 过 / 过 / 过 / 过 | AUTO | 核对中文标题、加粗和列表的 HTML |
| Python | packaging 24.2 | 包版本的规范化、RC 识别与错误捕获 | 过 / 败→过 / 败 / 败 | MODULE | 过 / 过 / 败 / 败 | MODULE | 默认模块未导出 Version。A 原工程改参数被拒，另建工程选择 packaging.version。B 和 C 同样选择子模块。保留 InvalidVersion |
| Python | simplejson 3.19.3 | 解析出货项，提取嵌套记录并稳定序列化错误例 | 过 / 败→过 / 过 / 过 | AUTO | 过 / 过 / 过 / 过 | AUTO | 读取嵌套商品并有序序列化，坏 JSON 保留 JSONDecodeError 及位置 |
| JavaScript | ms 2.1.3 | 轮班时长转毫秒并生成可读标注 | 过 / 败→过 / 过 / 过 | AUTO | 过 / 过 / 过 / 过 | AUTO | 时长双向转换，含小时、天和毫秒 |
| JavaScript | validator 13.15.15 | 校验入库 ISBN 和日期格式 | 过 / 败→过 / 过 / 过 | AUTO | 过 / 过 / 过 / 过 | AUTO | 核对 ISBN 及有效与非法日期 |
| JavaScript | big.js 6.2.2 | 金额乘件数打折后固定两位并检查无效金额 | 过 / 败→过 / 过 / 过 | AUTO | 过 / 过 / 过 / 过 | AUTO | 核对精确折扣、两位小数与非法金额的原错误 |

工作量按描述符和手写外语文件的非空行数计算，不含上游源码和自动生成的绑定。A 的两项 Rust 包装各需 1 行 Rust 和 7 行 Cargo 配置。A 的 cppcodec 转发头只有一条 include，单列为 BRIDGE。包装中自行把失败映射为 −1 的个案未计入原始错误传播。

隔离复核还清除了额外包含路径。A 的两项嵌套目录在声明后仍安装失败。B 和 C 使用同一上游文件、声明和调用，安装后移开输入目录，两端仍与原生输出相同。这证明第二项不再需要平铺目录，第五项无需增加转发头。主复验脚本仍为第五项设置过包含路径，该结论来自独立隔离收据。

本地核对依据为 A、B、C 的逐阶段记录汇总 `e95be7d675dc`、`3dc3eebaf699`、`47cd22fea685`，目录隔离收据依次为 `2386b64f4f6d`、`ae427ca46110`、`0e3711af1654`。业务主体逐行相同。两项 Rust 改为直接导入原库，其他 16 项的完整调用源码相同。

## 发现机制与责任

### 六种语言分别怎样接入

`src/cli/package_install.rs` 调用 `src/interop/mod.rs::prepare_install`，按来源生成 Ku 模块和描述符。`src/cli/interop_binding.rs` 将目标、编译器、实现、依赖内容和许可文件摘要纳入缓存键，加独占锁后以 `verified_bridge` 校验桥库。离线缺件或损坏会报错。解释入口经 `src/interop/runtime.rs::invoke`、`call_bridge`，LLVM 成品经 `src/interop/native_host.c`。两端遵守 `src/interop/abi.h` 的调用及释放约定。ABI v1 直接传递空值、整数、布尔和带长度的文本。复杂值按各语言规则转换，或留在所属宿主。

| 语言 | 发现及验证 | 运行及边界 |
|---|---|---|
| C | `src/interop/c_ffi.rs::prepare_install` 与 `src/interop/native/signatures.rs::load_exports` 通过 Clang 检查头文件。按实际声明、宏和包含路径提取候选，`c_exports` 与 `scalar_export` 限定可直接转换的签名 | `src/interop/native/codegen.rs::producer_source` 与 `wrapper_module` 生成生产端和 Ku 调用端。指针方向、借用及所有权需要可靠约定。本轮可显式声明末尾的整数输出指针，同时保留函数返回的整数和写出的整数 |
| C++ | `src/interop/native/demand.rs::collect_with_receivers`、`requests` 读取调用，`probe_function`、`infer_owner`、`inspect_calls` 让 Clang 验证候选及调用表达式。另支持显式声明类、方法或结果投影 | 编译器实例化具体调用，生成桥库。局部接收者由 `src/cli/native_owners.rs::bind`、`method`、`finish` 限制逃逸并安排逆序清理。复杂链式调用及任意模板实参仍受限 |
| Rust | `src/interop/provider_prepare.py::rust` 用 Cargo 解析依赖及锁定版本。`rust_exports`、`rustdoc_functions` 和 `rust_result_hints` 取公开候选及部分 Result 别名，统一处理 AsRef 和 ?Sized 的两种书写顺序，`checked_rust_functions` 用实际编译结果筛选 | `src/interop/rust_go.rs::build_rust` 构建目标产物。受支持的值、返回错误、字符串及标准时长按约定转换。对任意借用图和泛型组合没有完整覆盖 |
| Go | 同一生成器的 `go_functions` 读 `go doc -all`。接口及别名需要类型信息时，`go_typed_declarations` 结合 `go list -deps -export` 与 `go/types` | `go_wrapper` 与 `build_go` 生成、编译 cgo 调用。对象留在 Go 侧，带方法的接口可作受控接收者，时间值以带时区的文本传递。任意接口和回调组合尚未覆盖 |
| Python | `src/interop/python_prepare.py::select`、`verify_wheel`、`wheel_interface`、`unpack` 选择、校验和安装 wheel，可指定公开子模块。也支持本地源文件 | `src/interop/python.rs::prepare_bridge` 与 `src/interop/python_calls.py::_dynamic`、`_invoke`、`_serve` 交给 CPython。对象留在会话内，属性和下标按需取值，协程有显式等待路径 |
| JavaScript | `provider_prepare.py::install_npm` 校验锁和包完整性，安装时禁用生命周期脚本。`npm_scalar_declarations` 可读取声明以生成部分静态签名 | `src/interop/javascript.rs::prepare_bridge` 接入 Node。`src/interop/dynamic.mjs::dynamicRequest`、`dynamicApply`、`runScoped` 保留接收者，按类或函数选择构造或调用，显式等待可以继续访问结果对象 |

Python 和 JavaScript 的普通写法在 `src/cli/dynamic.rs::visit`、`argument`、`literal_argument`、`cast`、`awaited`、`close_block` 处理。宿主可在调用时查找成员，转成普通 Ku 值时仍要满足接收类型和生命周期限制。C 和 C++ 的 `stage_declared_layout` 仅对明确选择的嵌套目录补齐头文件和指定源文件，保留路径检查、16 层目录、128 项与 32 MiB 限额。未声明的 SDK 目录仍受自动发现范围限制。

### 产品里保留了哪些具体名称、版本和方法

产品含有真实的固定依赖。`src/cli_compression.rs` 和 `src/backend/c_compression_runtime.c` 固定 zlib 1.4 供标准压缩功能使用，编译和运行时均校验版本。`src/interop/python_prepare.py::package_api`、`select` 依赖 pip 自带的 `packaging`，包括 `Version`、`InvalidVersion`、wheel 标签和版本约束。用户安装同名的 packaging 库时，仍须按实际模块调用。

通用接入也有手写的类型规则。`provider_prepare.py::rust_duration_methods` 为标准 `Duration` 明列 8 个方法，包括四种总量、三种不足一秒的分量和零值检查。`go_wrapper` 显式处理标准 `time.Time` 的解析、编码和错误。C++ 生成器只支持有限的标量、文本和容器形状。这些规则仍需手工维护。例如 html-escape 0.2.13 原业务在第十九轮未发现支持的签名，本轮识别其公开的字符串约束后，直接调用的解释与 LLVM 成品输出都与原生 Rust 一致。

对提交 `c6a4e66d` 下 388 个已跟踪的 `src` 路径以历史 72 项、本轮 18 项和 Axios 的名称、冻结样本版本及一组方法和输入做字面检索，重点核对 40 个接入相关文件。除上述实际依赖外，命中包括通用 JSON、Rust 与 Go 的格式化模块、超时变量及生成模块的默认版本等。未发现以样本包名、样本版本、Axios、指定业务输入或预期输出分派特例以改变调用结果的产品分支。该结论限于本次检索和代码审阅覆盖的范围。试验程序、原生参照、开发者声明和自动生成的产物分开计。

### 一千个符合现有能力的库需要多少官方代码

按现有生成机制推断，如果每个库的发布格式、构建工具、目标、签名、依赖、生命周期和资源用量均已落在支持范围内，预计需要逐库新增的官方产品源码是 **0 行**。调用方仍有安装、选模块、锁定依赖、业务代码、必要的声明和验证工作，也会产生缓存与绑定文件。新增一种不支持的通用类型或所有权关系会触发额外实现工作。本轮没有做一千个库的实测，也没有验证一千个依赖同进程共存。

### 八个 C++ 样本为什么超限，实际降低了什么成本

第十九轮八份失败命令都包含 `-ast-dump`，且没有 `-ast-dump-filter`。当时 `src/interop/c_ffi.rs::prepare_install` 主要对较大的带前缀目录优先按调用探测。其余路径经 `src/interop/native/signatures.rs::load_exports`。若 `namespace_hint` 在有限头文件内容中找不到可用的命名空间，Clang 就会连同系统头、模板及实现细节一起转储。八条日志均记录超过 8,388,608 字节，未保存超限后的完整长度。短名称子串可能过度匹配是另一项风险，这八次失败的实际命令没有使用该过滤器。

本轮对较大的模板头增加优先按消费表达式探测的条件。`src/interop/native/demand.rs::cpp_probe` 对自动平铺 SDK 使用 C++17、包含目录和目标编译配置。`infer_owner` 先查名字，再核对公开声明的来源。`inspect_calls` 通过 `decltype` 和转换检查筛选表达式，验证过程中无需执行构造器。名称列表仍限 8 MiB，类声明限 2 MiB，单个自由函数或表达式探测限 512 KiB。`src/cli.rs::run_build_process_capture_stdout` 保持有界读取。未增加用户运行时依赖。部分路径仍解析 Clang 文本，仍可能回退到整份 AST，本轮陌生库 json11 在 A 与 B 的自动发现中均触及原上限。

| 库 | R19 首装 ms | 本次首装 ms | 旧 RSS MiB | 本次 RSS MiB | 捕获 stdout B | Clang 调用数 | AST 查询数 | 结果 |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| pugixml | 547.863 | 380.557 | 68.72 | 68.58 | 0 | 1 | 1 | 无已验证调用 |
| nlohmann/json | 1335.848 | 2124.516 | 18.17 | 133.98 | 1100600 | 3 | 3 | 无已验证调用 |
| tinyobjloader | 850.234 | 398.434 | 90.55 | 90.67 | 0 | 1 | 1 | 无已验证调用 |
| toml++ | 1433.657 | 749.14 | 149.14 | 149.31 | 0 | 1 | 1 | 无已验证调用 |
| argparse | 1354.314 | 684.956 | 131.77 | 131.80 | 0 | 1 | 1 | 无已验证调用 |
| rapidcsv | 1114.0 | 494.22 | 未记录 | 103.05 | 0 | 1 | 1 | 无已验证调用 |
| Mustache | 793.0 | 2219.823 | 未记录 | 136.64 | 794087 | 8 | 3 | 安装和检查通过 |
| cxxopts | 4452.0 | 2918.488 | 未记录 | 159.92 | 1085785 | 8 | 3 | 安装和检查通过 |

上轮 8 次未过滤的 AST 输出各超 8,388,608 字节，合计大于 67,108,864 字节。本次全部捕获 2,980,472 字节，其中 AST 列表和声明 2,979,736 字节，合计减少超过 95.55%。工具调用 24 次，其中 AST 查询 14 次。8 MiB 拦截 0 次。安装和检查成功 2/8。
8 次初次安装墙钟合计从 11880.916 ms 变为 9970.134 ms。仅前 5 项有可配对的旧 RSS，各组最大值从 149.14 MiB 变为 149.31 MiB。新 8 项中的最大值为 159.92 MiB。这是安装进程树的 time -l 记录，没有独立解析阶段 CPU 或内存分解。新侧额外运行测量包装，未做同环境交替采样。不能由输出降幅推算解析或内存降幅。

Mustache 同一锁文件两次 LLVM 构建 168.928 / 117.929 ms，两次产物摘要相同。后续运行和构建的 Clang 记录 6 项，其中 AST 查询 0 次。无直接的缓存命中计数。
cxxopts 同一锁文件两次 LLVM 构建 126.413 / 115.516 ms，两次产物摘要相同。后续运行和构建的 Clang 记录 6 项，其中 AST 查询 0 次。无直接的缓存命中计数。

命令计数包括版本和目标查询，合计跨安装与检查，未计 Ku、测量脚本和 Clang 内部子进程。输出只计 stdout，不含 stderr。未解析成功而输出为 0 的探针仍有成本。最后三项取早期公开最小程序，不能据此判定完整业务。

其中五个零字节探针都以 Clang 状态 1 结束，nlohmann/json 的第三次探针也返回 1。这六个项目的自动诊断指向“消费端没有经编译器验证的调用”，建议声明类、方法或函数。诊断能区分输出超限和调用未证明，不能精确解释每个缺失的方法或参数组合。两次构建哈希相同且后续未再导出 AST，说明可复用已核实的声明，无法据此计算精确缓存命中率。测得的降幅针对捕获的工具输出总量，未对每个声明标注相关性。计时范围是首次安装，未隔离纯发现或纯解析成本。

### C 指针能否原样保留后交回原库

受支持的不透明对象可以。`src/interop/native/signatures.rs::opaque_contract`、`opaque_export` 核对同一个类型的无参创建、单参销毁及以该指针为首参的借用操作。原生对象内部的字段和布局不必暴露给 Ku。其余参数受整数和布尔等签名规则限制，返回另一根未知指针也不在这条路径内。

`src/interop/native/codegen.rs` 生成每桥库每线程 64 个槽位，以 24 个随机字节编码出 48 位十六进制标记。真实地址留在槽内。`ku_native_reserve` 先准备标记再创建对象，构造返回空时撤回标记。`UsePointer` 在调用中临时撤下对象，返回再恢复。`ClosePointer` 先使标记失效再调用原库销毁函数。显式句柄需要按约定释放。受控局部接收者由 `src/cli/native_owners.rs::finish` 在成功创建后安排清理，本轮补上直接丢弃构造结果的路径。

目前仍要求构造、销毁和借用的显式约定。任意来源的裸地址、无析构的外部借用指针、跨线程或跨任务保存、带层级所有权的子对象不能由此推定安全。保留身份也不赋予读取或写入权限。

候选 B 的不透明 C 对象专项在两端均观察到第二次构造返回空的错误、错误后的正常返回以及活对象计数 1、2、2。显式输出局部句柄、重复关闭、两种替换和闭包捕获这五种用法都在检查阶段被拒绝。C 与对应 C++ 专项的原始收据摘要分别为 `0a7e83fa912a` 和 `53df02591dbd`。

### 转换字符串或字节时谁释放原指针

释放责任由原库约定决定。相同的 字符指针 可表示静态存储，也可表示必须调用配套函数释放的内存。前者见 [curl_version](https://curl.se/libcurl/c/curl_version.html)，后者见 [curl_easy_escape](https://curl.se/libcurl/c/curl_easy_escape.html) 要求的 `curl_free`。这里只用公开接口说明所有权差别，未将两个接口计入运行验收。

- `src/interop/native/signatures.rs::scalar_export` 只在明确约定 `borrowed_cstr` 的 只读字符指针 上立即复制文本。桥释放自身副本，原指针仍归原所有者。返回类型只是可写的 字符指针 时，当前借用路径更窄，不能直接套用。
- 指定 `owned_cstr` 和释放函数后，`src/interop/native/codegen.rs::emit_c_result`、`ku_native_offer_owned` 暂存原地址及配套释放函数。每线程只接收一个待释放结果。接收失败会对已返回的非空原指针调用配套释放函数。接收成功后，由 `ku_interop_free_v1` 经 `ku_native_release_owned` 先清除登记再释放原地址。字符串扫描限 1,000,000 字节，调用方仍须保证有效地址、可读范围、有效期和终止符。
- 解释器由 `src/interop/runtime.rs::text`、`convert_result` 校验类型和 UTF-8 并复制，`Output::drop` 负责归还。LLVM 宿主 `src/interop/native_host.c` 在校验失败、复制分配失败和成功后都调用提供方的释放入口。Ku 副本独立存活。
- 约定 `written_utf8` 时由桥提供受限容量的缓冲区并按写出字节数检查结果。负数和超过容量均拒绝。当前 `BridgeType::Buffer` 仅允许输入，ABI v1 没有可接收任意原始指针及长度的通用二进制返回类型。若需要这种字节复制，仍须适配层明确可读长度、有效期与配套释放，不能把含零字节的数据当作 C 字符串。

候选 B 的可写输出专项两端均观察到容量越界、上游错误 −27、上报长度超过容量、成功写出中文及最后调用次数 3。容量越界的第一次尝试未调用上游。原始收据摘要为 `7c3add61c40d`。

### 原库工作与 Ku 额外负担

原库规定的子模块、构造参数、编码、时间语义、异常和业务收尾仍由调用方负责。例如 TinyDB 的显式关闭与重开、工作簿写完后关闭、ZIP 指定输出类型，或者调用库要求的配套释放函数。清理临时对象引用不能替代这些业务动作。

Ku 额外引入了导出名称映射、包入口不匹配时的 `--module` 选择、无法由类型推导的 `ku.interop` 声明、部分受控对象的作用域限制及显式接收类型。指定某个上游公开模块是正常业务选择，必须通过额外安装选项选出它则另记为 MODULE。原库要求说明谁拥有内存，Ku 还可能要求把借用、缓冲区和释放合同再写成描述符。普通路径不足时，手写 Ku 桥接协议、手动维护 Ku 句柄或写第二语言包装也需单独核算。工具自动生成的桥库和绑定不计为用户手写代码。

例如原 tiny-regex-c 调用需要同时处理返回偏移和写入长度。本轮补 7 行描述符后，原输入在解释入口和两次 LLVM 成品中均得到 `5、7、0、5、-1`，未将缺号的负数变成 Ku 异常。这项归 DECLARATION。C++ 的 pugixml 和 tinyobjloader 旧写法还显式关闭句柄。另测局部接收者后，可省掉显式关闭，原声明仍然必需。
