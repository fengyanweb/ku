# 第十七轮综合验收 R01–R36

按上轮原范围（历史文件 `docs/ku-round16-acceptance.md`）逐行复核。25 PASS，11 PARTIAL。并发 36 行在[独立矩阵](ku-round17-concurrency.md)，不可重复相加。PARTIAL 内含未能支持、未实测和样本不足的项目。仅适用于各行所列的候选与平台。

证据根为本轮 `target/r17/`。A、B、C、D 身份见[总览](ku-round17.md)。路径名的历史 D 后缀由复跑脚本保留，以父目录和实际 CLI 哈希判别。F 是产品迭代期的独立 Rust 测试组。最初使用符号链接的两次外库准备在业务前被拒绝，保存在 `B/failed-recovery`，更换为私有实际目录后才有业务结果。

| 编号 | 检查 | 状态 | 证据与范围 |
|---|---|---|---|
| R01 | Rust 库测试 | PASS | libD17 串行，1049 成功，0 失败，4 项原有忽略另列。C 的 libLast 为 1048，新增 C 宏位置测试。 |
| R02 | 原有可选及忽略测试中的可运行项 | PASS | 最终库测试程序 optD-source。optLocalD.log 私库等待者与本地 TLS，optPublicD.log 公开只读 Git 固定提交与锁定恢复，optDemandD.log 100 万次有界提交均通过。首次只读私库权限失败保留。 |
| R03 | CLI 契约及集成测试 | PASS | cliD17 命令契约，taskF 121 项，stealF 1 项，httpBindD 核对绑定拒绝。实际安装见 R21。 |
| R04 | 178项独立语言组合 | PASS | D/matrixEndD 原 178 个成功及预期拒绝逐行验证。 |
| R05 | 153项语言边界 | PASS | D/boundaryEndD.jsonl 的 153 行 rust_ok 与 llvm_ok 均真。 |
| R06 | 200项开发体验 | PASS | D/dxEndD.jsonl 的 attempts=200，failures 为空。 |
| R07 | 所有权专项 | PASS | ownF 137 项。D/endpD.log 9 项及 D/upgrade.log 中已移交 listener 再使用于检查阶段拒绝。 |
| R08 | 异步箭头专项 | PASS | D/arrows/d.json 含 29 项和等价写法 IR 对照。 |
| R09 | 嵌套字段和数组写回 | PASS | B/places.log 与 B/places-release.log 各 148。本轮后续修改不涉及写回，未换名计作 D。 |
| R10 | 旧有及新增跨入口差分 | PASS | D/diff/productD.jsonl 48 项、D/rebind-d.json 17 项、D/child/ordersD.json 12/12。修复上轮三个独立异步 PG 分歧。移交 API 的已声明限制另列。 |
| R11 | 九项迁移版冻结程序 | PASS | D 与 C 的 comparisonD.jsonl 分别对照 ship16d。迁移组各 9 项三入口均通过，历史组原样 6/9，未替换输入。 |
| R12 | Task 帧和资源预算 | PARTIAL | D/instrument.log 28 格，D/frames.jsonl 40 项，D/framesD.jsonl 16 项。退租与预算压力已测。未验证所有驱动共享同一全局资源上限。 |
| R13 | JSON及整数优化 | PARTIAL | scalar、structured 逐项结果和依赖相同，标量 Task 对照程序字节一致。structured 的 CPU 与墙钟存在不利样本，见性能报告，未宣布等效。 |
| R14 | PostgreSQL及MySQL | PASS | D/pgbarD、D/pgcasesD 与订单，B/mysqlD.jsonl、B/http_mysqlD.jsonl 均核对释放。独立 PG 修复另有 pgwork/pg_retire-shipD.json 取消及同池恢复。 |
| R15 | TCP及HTTP | PARTIAL | D/tcpD.log、D/faultsD.log、D/obsD、D/activityD 及三代短连接。直登降低短 TCP CPU，普通 /ok 的尾延迟仍有波动。 |
| R16 | UDP、DNS、TLS | PARTIAL | D/net/d.jsonl 51 项含预期拒绝。DNS 在途合并、D TLS 31 例已验证。TLS 的服务端、移交及全部平台并未统一。 |
| R17 | 六语言库调用 | PARTIAL | 历史 18 项按原声明条件，陌生库的完整覆盖仍有缺口。D/foreign/sixD 另有热态和独立入口，D 未经预检冷首单 C22 有 504。 |
| R18 | 外部对象生命周期 | PARTIAL | 真实 Axios、嵌套对象、作用域错误退出、宿主强制退出和迟到引用拒绝。没有覆盖任意双向回调重入和任意库崩溃时的析构。 |
| R19 | 版本管理 | PASS | B/manager.log 离线切换和 platform15/last17d/switch.jsonl 真实回退。管理器与基线源一致，在线升级 NOT RUN。 |
| R20 | ku_modules与全局缓存 | PASS | platform15/last17d/current 与 cache.log，隔离 HOME、KU_HOME。包含整体搬移、缓存和缺件恢复。 |
| R21 | 安装器与工具链身份 | PASS | testkitD、id-ship17d.json、platform15/last17d/installed.jsonl、D/usage 独立路径。仅本地 macOS ARM64。 |
| R22 | 编译缓存及异常恢复 | PASS | D/cacheD.jsonl 的 24 项及安装切换回退。包括同时间戳变化，不以版本字符串代替身份。 |
| R23 | VS Code 实际隔离扩展宿主短测 | PASS | 隔离实际扩展宿主见 arrows-last.log、menuB-c.log。使用 B 和旧 CLI 的短回归，未在用户日常环境安装。B 菜单第一次压力保护中止未计通过。D 的追加复跑在宿主启动前因内存压力等级 2 被原保护拒绝（passD17-host.log），没有将 B 的结果记为 D。 |
| R24 | WASM原有能力 | PASS | wasm5/ku-round13、14、15 各 14、6、48 项，含预期编译错误、预算拒绝和浏览器不支持的诊断。Node 运行本地 WASM，不是浏览器实跑。 |
| R25 | Stage1–5自举相关工具 | PASS | passD-stages.log、passD-graph.log、passD-ops.log 是 B 候选，由早期脚本命名。Stage1–5、图的两入口各 20、标量与活跃性 224。未完成全语言自举。 |
| R26 | 严格 Clippy | PASS | headerLint 为最终产品源码，llvm-native --all-targets --locked --offline，-D warnings 单任务。 |
| R27 | Rust格式检查 | PASS | fmtD17 为 cargo fmt --all -- --check。 |
| R28 | Python工具格式、lint和类型检查 | PASS | pyEnd、lintEnd、fmtPyEnd、tyEnd。改动的 Python 文件及新增工具，包含 LLVM 适配器脚本。 |
| R29 | ASan适用专项 | PASS | D/frames.jsonl（39 个插桩记录，另一个 scope164 在构建时拒绝）、重绑和 tcpwork/extra-collision/sanitize.log 的插桩组件，未称 SDK 整体消毒。 |
| R30 | UBSan适用专项 | PASS | 同组组件启用未定义行为检查，范围同 R29。 |
| R31 | 运行时ABI一致性 | PARTIAL | B、C、D 的 contract.log 各 150 声明，recheck-objects/negative 六处独立破坏均拒绝。自动检查边界未覆盖所有语言原语和 ABI。 |
| R32 | 独立工具链重建 | PARTIAL | fixedD6 的 5 对象、text/D6 的 2 对象、overrides、recheck-objects/same 的三次重建比对。完整制备仍依赖历史工具和已验 SDK 输入。 |
| R33 | 第三方协议扩展 | PASS | D/protocol 下 checkD 与 upgradeD，另有 D/foreign/wireD2 的独立协议发票与传输。D/upgrade.log 同步专用监听器已测，普通路由移交不在通过范围。 |
| R34 | 新功能维护成本验证 | PARTIAL | 组合现有原语的 8 类写法可只增加 Ku 源文件。增加新底层操作仍需各后端与运行时，见问题 8–13。 |
| R35 | 跨入口错误诊断一致性 | PARTIAL | 异步 PG 分歧已解决。专用 listener 有明确拒绝和 E0901，尚未统一每个入口的全部错误文本及能力检查阶段。 |
| R36 | 无外部环境的部署与按需装载 | PARTIAL | D/foreign/waitD.json 普通路径不要求启动外部宿主。可达外库分支的应用仍需对应运行环境和相邻资源，非完全自包含。 |
