# 独立异步入口中的 PostgreSQL

原样运行 订单用例（`tools/ku-round16/child_orders.py`）。独立入口、普通入口和 HTTP 服务各经过检查、Rust、LLVM 开发构建运行、LLVM Release 构建运行。上轮独立入口只通过检查。本轮本机调试工具链 devA 的十二项均通过。工具链 CLI 的 SHA-256 为 `6983d3b7691fad9cffdf8897e41727729727c926a78859eb354b47cb4bc981ae`，原始收据在 `target/r17/pgwork/ordersA.json`。这份结果仅代表该工具链。

## 原因和修改

- 解释器在异步上下文拒绝构造数据库客户端。现在 pg/mod.rs（`src/stdlib/pg/mod.rs`）的 `prepare_client` 在调用方检查配置，交给 interpreter.rs（`src/runtime/interpreter.rs`）既有有界 I/O 执行入口创建客户端。保留原来的同步路径。
- 独立 Task 原先只接受部分标准库导入，随后还会拒绝可能等待的普通函数。task_lower.rs（`src/ir/task_lower.rs`）统一可识别模块，在调用可能等待的普通函数前保存状态，重入时不再计算上游实参。native_requirements.rs（`src/native_requirements.rs`）从直接调用关系传播已识别的 PG 和文件读取效果。纯计算仍就地执行。
- bridge.rs（`src/backend/llvm/task/child/bridge.rs`）和 worker_call.inc（`tools/llvm-task8/worker_call.inc`）将允许的标量、字符串参数按所有权交给现有有界阻塞池，任务挂起，不保留指向可回收任务帧的借用。作业取消和实际退役沿用原队列及代际校验。k_child_io_budget（`tools/llvm-task8/worker_call.inc:31`）在作业仍可运行时返回 -1，沿用数据库操作自身期限，发现取消或过期代际时返回 0。它不提供 HTTP 请求的剩余毫秒。没有为每个请求创建线程，没有修改既有 HTTP PG 查询、连接池或严格重置路径。
- llvm_native.rs（`src/cli/llvm_native.rs`）选择 SQL 运行库和 libpq。新增两项 `task_helper_tests` 分别检查间接文件读取、纯计算、拒绝不支持的 I/O 组合，以及订单用例的独立 PG 绑定。

## 验证和边界

从工作树执行 独立订单检查（`tools/ku-round16/child_orders.py`），使用绝对 CLI 路径、新输出文件及隔离临时目录。脚本自行启动和关闭临时私库，无需生产数据库或结构迁移。四份输入文件校验值与上一轮的 ordersD.json 一致。三个执行入口下，独立异步程序均依次输出：

```text
2/667
4/2
0/0
pg
invalid schedule
1/250
```

脚本已核对服务响应和会话回收，临时私库已停，目录已清除。额外验证间接文件读取后对字符串做同步 trim，Rust 和 LLVM 都读回中文内容。此次本机链接出现 libpq.5.dylib 最低系统版本 26 高于目标 11 的警告，旧系统兼容性未证实。

独立 Task 在这个路径上使用有界工作池，等待期间仍占对应工作池名额。初次连接中的同步调用仍受连接超时约束，不能承诺立即中断。作业输入和输出受预算控制，辅助函数内部沿用原有分配路径。本结果没有证明任意资源可跨边界移动，也没有证明辅助函数所有瞬时分配都纳入同一任务预算。

## 独立安装复核

本机 macOS ARM64，独立候选 `ship17a`，源码 `aff6062cf750`，CLI `69aa2be0bb87`，SDK 库 `54c3d4ff9638`，默认 LLVM。以下均为该候选直接执行的收据，根目录为 `target/r17/`。数据库仅为脚本创建的回环临时 PostgreSQL 17.11。

| 输入及记录 | 实测结论 |
| --- | --- |
| `child/ordersD.json` | 原业务 12/12。独立异步入口输出与上文逐行一致。三种运行模式均未遗留 PG 会话。私库关闭和临时目录清除均为 true。 |
| `pgbarD/run.json` | 两组 HTTP PG 服务各挂起 8 个请求。池有 2、7 个名额时，库端实际观察到 2、7 个锁等待。服务线程数分别从 3 到 3。等待期间第九个独立请求分别用 325.166、283.042 微秒返回。两组最后 active_requests、parked、blocking 均为零。 |
| `pgcasesD/run.json` | 同一连接把 work_mem 改为 128kB，下一次借出恢复 4MB，查询出错后再次恢复。池满与等待超时分别返回 pool_busy、acquire_timeout。确认取消两次。执行结果不明保留 execution_unknown，后续独立读取成功。 |

这是不同的两条执行路径。后两行覆盖原生 HTTP 服务上的 PG 等待和严格重置，不能用来推断独立异步入口的数据库调用也不占阻塞线程。订单验证沿用原样例在同步辅助函数内部创建、使用并回收客户端。当前没有跨挂起迁移任意 PG 客户端的验证。

复现时设置 `CLI` 为独立工具链的绝对路径，`BASE` 为原对照工具链，`OUT` 为新的私有结果目录。需配置 `KU_PG_BIN`、`KU_PG_LIB`、`KU_PG_RUNTIME_DIR`，使用当前机器已有的匹配库。

按顺序验证三个入口的订单、阻塞屏障和连接复用，最后一组用基线对照。对应 `tools/ku-round16/child_orders.py`、`tools/ku-round15/pg_barrier.py` 和 `tools/ku-round15/pg_cases.py`。

## 同一工作池上的文件读取

独立 Task 直接调用 `fs.read` 时，借用的路径允许调用者在等待返回后继续使用。为避免取消时留下指向帧的引用，k_io_submit（`tools/llvm-task8/worker_call.inc:50`）在作业内按路径原长保存一次快照。结果沿用 k_child_read（`tools/llvm-task8/worker_call.inc:161`）的作业代号核对和结果移交。文件读取沿用现有同步 I/O 库。若系统调用仍在等待，工作池名额必须等物理操作结束才能回收。

文件等待工具 `tools/ku-round17/file_waits.py` 在 macOS 以命名管道暂停读操作。结果见 `pgwork/waits-shipA.jsonl`，解释、LLVM 开发、LLVM Release 三种入口各三组，9/9。

- 中文和空格路径、含 emoji 的文本、空文件、连续五次缺失文件和一次非法 UTF-8、再次读取原路径均符合预期。两类错误的既有代码均为 `read_failed`。
- 各入口在两道管道屏障中间执行 64 次成功和 64 次失败读取。两端均以 lsof 读取进程实际打开的数字描述符集合，解释器 4→4，LLVM 开发 18→18，Release 18→18。该检查只证明这些观察点未出现描述符增长。
- 旧子任务正在读管道时，将变量改绑到新的读取。写端保持 240 ms 后写入 5 字节 STALE 并关闭。三个进程写入前都仍在运行，旧管道也仍可写入。三次均只打印 replace、ready、done 三行后退出 0，未把迟到内容交给新任务。该试验不承诺取消可以抢占任意系统调用。

## 子任务在真实查询中被替换

pg_retire.py（`tools/ku-round17/pg_retire.py`）在隔离只读私库执行参数化查询。旧任务查询进入 PgSleep 后才放开父任务的控制管道。父任务把变量改绑到独立的新查询，时间从允许改绑开始计至 pg_stat_activity 中旧 PID 首次消失，包含外部 psql 采样耗时。SQL 等待 3 秒，查询自身超时保留 500 ms，不把到时返回解释为取消。

`pgwork/pg-retire-E.json` 使用调试 CLI devE `ef37cad23611`。Rust、LLVM 开发、LLVM Release 均先观察到一个活跃等待，回收观测值依次为 40.710、15.064、16.709 ms。三种方式仅打印 replace、42、done，结束均无遗留用户会话，私库停止和临时目录回收成功。该观测确认旧会话退役，不能据此保证写入型 SQL 的业务回滚。

复验工具为 `tools/ku-round17/pg_retire.py`。脚本在新的临时目录运行，依赖命名管道与本机 PostgreSQL 工具，不读取已有数据库。

## 中途候选 B 独立安装

`ship17b` 源码 `16ef43eeb299`，CLI `75e9e60a53bf`，SDK bundle `4bea67384f35`，库 `a8676b2dcd1d`。收据与脚本摘要见 `target/r17/pgwork/verify-shipB.json`。

pg_retire.py（`tools/ku-round17/pg_retire.py`）在该工具链上三种运行模式均通过。观察到旧查询进入 PgSleep 后才释放控制管道，旧会话 PID 首次消失分别用时 42.556、38.921、13.179 ms。三个新查询都输出 42，退出时其他客户端会话均为零。详见 `pgwork/pg_retire-shipB.json`。已关闭并清除本次只读临时私库，无数据库迁移。

`pgwork/file_waits-shipB.jsonl` 中 9/9，三个入口在 128 次读操作前后数字描述符集合保持一致，数量依次为 4→4、18→18、18→18。被替换的子任务仍在系统读取中，只有新任务的结果可见。没有提前释放尚未结束的工作池名额。

HTTP PG 保留原等待和清理验证。`B/pgbarD/run.json` 两组分别观察到 2、7 个真实数据库锁等待，第九个请求在放行前分别用时 296.250、325.458 微秒。两组最后活动请求数均为零。`B/pgcasesD/run.json` 中相同 PID 的 work_mem 从 4MB 改为 128kB，再借时恢复 4MB。错误后可再借，确认取消两次，最终 parked 和 active_requests 为零。

原订单矩阵 `B/child/ordersD.json` 12/12，四份源文件的 SHA-256 与 A 一致。独立入口检查成功，解释、LLVM 开发、LLVM Release 均输出上文六行，退出码 0，退出后私库用户会话均为空。脚本记录 private_pg_stopped、temp_removed 均为 true。该结果保留原有在普通辅助函数中创建、查询、释放连接的写法。

## 候选 C

`ship17c` 源码 `d9d7c77b300b`，CLI `d74ca16741a3`，SDK bundle `825b7e15adea`，库 `20a3133d862d`。本机使用隔离 PostgreSQL 17.11。收据均位于 `target/r17/`。

- `C/child/ordersD.json` 中 `async.ku`、`main.ku`、`plan.ku`、`service.ku` 的 SHA-256 与 B 逐项相同。普通、独立异步和 HTTP 三个程序分别通过检查、解释、LLVM 开发和 Release，合计 12/12。两种命令行入口都输出上文六行，9 次运行结束后数据库会话记录均为空，临时私库已停止，临时目录已回收。
- `C/pgbarD/run.json` 两组各有 8 个挂起请求，阻塞作业和延期数均为零。2 / 7 个池名额分别观测到 2 / 7 个锁等待。第九个计算请求用时 15,410.833 / 361.375 微秒，均在放锁前完成。进程线程数分别保持 3→3 / 4→4。放锁后 8 个响应逐一匹配，恢复查询成功，挂起与恢复次数分别为 26/26、36/36。第一组这次用时高于 B，单次观测不能判定稳定性能变化。
- `C/pgcasesD/run.json` 复核同一 PID 的 work_mem 从 4MB 改为 128kB、再借恢复 4MB，查询错误后仍能再借。池满和获取超时分别返回 503，确认取消 2 次，最终 36 次挂起全部恢复，无活动连接或请求。

收据复核（`tools/ku-round17/check_network.py`）的摘要见 `pgwork/check_network.json`。其中 `C.postgres` 来自这次实装。独立 PgSleep 回收及文件管道边界仅复核了 B 的脚本、收据校验和与逐项结果，未作为 C 新实跑。B→C 的 `src/` 变化只涉及两个外库准备脚本，18 个固定对象散列相同，CLI 和 SDK 身份分别保留。

## 最终 D 的实际执行

- `D/child/ordersD.json` 实跑三入口各四项，全过。`D/pgbarD/run.json` 两种池规格的第九请求分别 285.250 / 290.125 µs，均 3 → 3 线程。`D/pgcasesD/run.json` 取消 2 次、挂起与恢复 37/37、重置后 4MB。
- `pgwork/pg_retire-shipD.json` 独立执行观察到 PgSleep。Rust 解释、LLVM 开发、Release 对应旧 PID 消失的耗时为 42.028 / 15.334 / 36.329 ms，私库停止，目录清理。`pgwork/file_waits-shipD.jsonl` 9 项文件读等待，每组描述符分别保持 4 → 4、18 → 18、18 → 18。
- `pgwork/check_network-shipD.json` 同时读取 D 的等待与传输数据。`pgwork/check_network_D.json` 保留较早的 D 等待、B 传输及子树计数。两个摘要覆盖范围不同。
