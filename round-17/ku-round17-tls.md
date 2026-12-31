# TLS 与纯 TCP 的资源边界

## 47. 握手和读写能否挂起

已有明文连接可以通过 tls_client 指定主机名和信任根，也可通过 tls_server 配置服务端证书和私钥进行握手。升级消费原句柄，失败也不能再取回明文连接。随后在获得的句柄上调用 read、write 和 close。读到的数据可能少于请求长度。服务端角色测试中 Ku 在已连接的回环 TCP 上接受独立对端发起的 TLS 握手。HTTP 测试中，由内置服务路由向上游发起 TLS 连接。这两种结果均不能作为内置 HTTP 监听直接支持 HTTPS 的证据。现有 net.client 的直接 TLS 配置仍有限制，使用显式升级。

操作表（`src/stdlib/net_ops.rs:149`）记录两种握手的参数、返回类型、等待类别和移动合同。独立任务在 task.rs（`src/ir/task.rs:4226`）按 `consumes` 结束旧所有权，普通函数和服务（`src/backend/llvm/owned/ops.rs:77`）按接收者选择读写和关闭。三者共用原有 rustls Session::step（`crates/ku-native-http-client/src/lib.rs:441`），未复制第三方实现或引入额外依赖。每次推进先处理待发送记录，读取优先消费已解出的明文，写入从上次接受的偏移继续。最多进行 16 次传输调用，然后返回需要的方向。握手校验失败不会降级。

| 入口 | 等待及资源归属 |
| --- | --- |
| Rust 异步执行 | Transfer::acquire（`src/runtime/interpreter/network/park.rs:14`）取走流并把原槽设为 Busy。 Channel::poll（`src/runtime/interpreter/network/tls.rs:21`）将 TLS 读写兴趣交回 Network::interest（`src/runtime/interpreter/network/park.rs:168`）。成功恢复独占句柄，错误或取消丢弃失效流。 |
| LLVM 独立 Task | k_child_secure（`tools/llvm-task8/secure_start.inc:32`）先预算新对象再移动 socket，旧同步门不做字节复制。推进分支（`tools/llvm-task8/secure_step.inc`）保持 NET_WAIT、NET_STEP、原 job 代际、写偏移和绝对期限。复用连接完成后不再需要的地址索引空间存方向。取消必须经过原有作业退役。 |
| LLVM HTTP 路由 | 挂起分析（`src/backend/llvm/owned/suspend.rs:84`）和 k_tls_start（`tools/llvm-server5/wait_secure.inc:75`）把连接、实参、结果槽和偏移保存在原服务帧，先推进一次，需等待才返回原事件循环。k_tls_step（`tools/llvm-server5/wait_secure.inc:21`）识别读、写、超时、取消和校验失败。 |
| 普通同步调用 | 仍按同步语义等待，同步线程不能在此期间执行其他请求。没有把这个路径统计为任务挂起。 |

关闭只尝试发送 close_notify，析构不会无限等待对端。协议库内部的加密缓冲与操作系统 socket 资源未全部计入 Ku 帧预算。各入口已共用传输状态机，执行环境和调度登记依然有差别。

## 候选 A 实测与修复依据

macOS ARM64，`ship17a` CLI `69aa2be0bb87`，本节收据均在 `target/r17/`。使用环回临时端口、每次新建的测试 CA 和 Python SSL 对端。执行时清除手工挂起开关，服务只配置一个事件循环。

- `net/d.jsonl` 原网络矩阵 51/51，包含同步 TLS 双向、错误域名诊断和所有权负例。
- `pgwork/tls-shipA.jsonl` 首次异步矩阵 17/19。三入口都通过握手、连通、同一条 TLS 消息分两次读出 world 和 :ok、错误主机名、握手超时与 HTTP 路由。重复使用旧明文句柄由检查阶段 E0901 拒绝。
- LLVM 开发和 Release 在握手停住、对端暂不回包时分别观察到 parked=1、resident=1、running=queued=blocking=deferred=0。慢握手期间健康请求成功。取消时请求端复位，Rust、开发和 Release 中上游观察到连接关闭分别为 0.980、0.218、0.124 ms，均早于 1300 ms 期限。两份原生收据在成功、拒绝、取消后等待计数和 HTTP buffer_bytes 都回到零。Rust 未采此服务监控，未据此推断其线程计数。
- `pgwork/tls-stop-A.jsonl` 中三次读超时为 252.203、252.409、252.271 ms，代码 read_timeout。首次子任务脚本把括号表达式接在上一个调用之后，检查器认为继续调用 Task 并拒绝。改用显式等待子任务并传播错误的写法重放，`tls-stop-A2.jsonl` 三入口在替换等待中的子任务后只输出 fresh，独立对端在 297.746、300.560、298.600 ms 观察到退役。`tls-stop-A3.jsonl` 六项区分收到可信 close_notify 的 end_of_stream 和裸 FIN 的 tls_error。
- 多记录测试使用 532,000 字节，接收方将缓冲设为 32,768，先暂停 60 ms 再分段接收。Rust 完整收到，LLVM 两种构建都收到 0 字节并退出 1。隔离诊断 `pgwork/rec/out` 证实握手和复制已成功，写前资源核算失败。`pgwork/plain-16A2.jsonl` 又在明文复现。10,000 字节写出后，读 65,536 字节只返回一个字节，再次写失败。10,001 与 532,000 字节连首次写都未提交。
- k_scan（`tools/llvm-task8/scan.inc:9`）原来对字节套用目录数组 10,000 个元素的限制。修正为校验字节所有权、地址范围、长度与既有 KU_BYTES_MAX_LENGTH，短读仍按完整容量记账。数组上限、内存总预算和超时均未调整。相同程序的隔离探针 `pgwork/rec/fixed` 记录两次方向 2 后写完，接收端 SHA-256 为 `63bb2d72ad3b1db18cc9b7082ef922824c9ce20defdbf331ba4fbc40bfe47b9a`。隔离探针不是最终工具链验收。

## 48. 纯 TCP 成本

固定 Task 适配（`tools/llvm-task8/secure.py`）在握手时才引入 TLS 会话与函数指针，明文连接头不增加会话字段。子任务的 job 复用原有字段空间。普通连接的提交、完成和释放路径增加了状态分支，不能承诺指令数完全不变。

`pgwork/plain-16A.jsonl` 在旧版 ship16d 与候选 ship17a 使用相同输入构建并运行 Release。同步程序 89,008→89,168 字节，独立异步程序 178,800→179,024 字节。四份 Mach-O 的动态依赖均仅 libSystem，nm 未列出 rustls 或 secure FFI 符号，二进制中未找到 rustls::、webpki:: 字面量。这个对照也包含期间其他编译器变化，体积差不能单独归因于 TLS。这里未以文件大小推断吞吐或 CPU。

## 复现

在工作树根目录运行。CLI 和 BASE 为两个独立工具链的绝对路径。OUT 指向新建的私有输出目录。测试要求 macOS 的 nm、otool、OpenSSL 和具有 SSL 能力的 Python，不访问公网。

使用 `tools/ku-round17/tls.py` 记录 TLS 实测，再以 `tools/ku-round17/plain_tcp.py` 对照基线和候选工具链下的明文路径。

tls.py（`tools/ku-round17/tls.py`）包含完整 Ku 代码及双向 TLS 服务端、错误和清理用例。plain_tcp.py（`tools/ku-round17/plain_tcp.py`）使用独立进程测试明文收发、10,000/10,001/532,000 字节边界和短读后的再次写入。

## 候选 A 后的复验

调试工具链 devE 的 CLI 指纹 `ef37cad23611`，child-net.o `c9cc11d0fb76`，child-http.o `d64518d8cad0`。检查和执行都由该工具链发起，未用隔离探针替换任何组件。

- `pgwork/tls-devE.jsonl` 扩展后 31/31，含十种情形 × Rust、LLVM 开发、LLVM Release 加一项旧句柄拒绝。多记录三组均收到全部 532,000 字节，SHA-256 与上文一致。读超时实测 252.361、252.243、250.951 ms。子任务被改绑后对端在 299.263、298.872、297.842 ms 观察到关闭，早于 1300 ms 读期限。HTTP 握手中止后上游关闭用时 1.011、0.073、0.063 ms。两个 LLVM 进程均在握手、读期间各观察到一个挂起，最后归零。
- `pgwork/plain-16E.jsonl` 7 个组均通过。明文 TCP 输入 10,000、10,001、532,000 字节在三入口逐一核对全部字节。每次还用 65,536 的请求量读单个字节并完整回写，随后收到 y 且退出 0。同步和普通异步的 Release 程序体积、依赖与 A 相同。

## 中途候选 B 独立安装

`ship17b` 源码 `16ef43eeb299`，CLI `75e9e60a53bf`，SDK bundle `4bea67384f35`，库 `a8676b2dcd1d`。收据与脚本摘要见 `target/r17/pgwork/verify-shipB.json`。

- `pgwork/tls-shipB.jsonl` 为 31/31。三个入口多记录传输都收到 532,000 字节，SHA-256 与原文相同。读超时 252.314、252.268、252.170 ms。改绑后独立对端在 301.585、298.130、298.828 ms 观察到关闭。HTTP 握手中断到上游关闭分别用时 1.550、0.106、0.068 ms。两个 LLVM 入口都在握手、读等待期间观测到一个实际挂起，取消后归零。
- `pgwork/plain_tcp-shipB.jsonl` 共 7/7，包括两个 ship16d 对照组和五个本次候选组。同步 / 独立异步 Release 体积分别从 89,008 / 178,800 变为 89,168 / 179,024 字节。动态依赖仍仅 libSystem，未观察到引入 TLS 库。三个入口的三种输入长度和 65,536 容量短读后再次写入均通过。
- `B/net/d.jsonl` 原网络矩阵 51/51，包含同步 TLS 服务端、客户端、主机名错误、错误码及旧句柄拒绝。该结果与新增异步矩阵分别计算。

## 候选 C

`ship17c` 使用源码 `d9d7c77b300b`，CLI `d74ca16741a3`，SDK bundle `825b7e15adea`，库 `20a3133d862d`。实际安装执行的 `target/r17/C/net/d.jsonl` 共 51/51，包含 TLS 客户端、服务端、错误主机名及其错误码检查。原网络矩阵与异步专项分别计数。

离线复核工具（`tools/ku-round17/check_network.py`）对比 B、C 身份和 18 个固定对象，逐项检查 B 脚本和原始收据的 SHA-256、532,000 字节收发摘要、取消后的关闭时间、纯 TCP 引用和短读。摘要见 `target/r17/pgwork/check_network.json`。B→C 的 `src/` 变化仅有 `src/interop/provider_prepare.py` 和 `src/interop/python_prepare.py`，固定对象逐一相同。异步 TLS 31 项和 TCP 7 项只引用 B 的结果，未把它们当作 C 的新增执行数。CLI 与 SDK 的二进制身份已经改变。

## 最终 D 的实际执行

`pgwork/tls-shipD.jsonl` 31 项。顺序为 Rust 解释、LLVM 开发、LLVM Release，读超时 251.707 / 251.461 / 251.124 ms，句柄改绑后对端关闭 299.698 / 298.827 / 299.472 ms，HTTP 客户中断到对端关闭 0.881 / 0.102 / 0.087 ms。均核验 532000 字节传输摘要。`pgwork/plain_tcp-shipD.jsonl` 7 项含两个十六轮对照和五个新入口，普通同步 TCP 程序从 89008 到 89168 B，异步从 178800 到 179024 B。实测存在体积差，不把没有新增 TLS 动态依赖写成体积不变。

四组校验表 `pgwork/verify-shipD.json`，逐项复核 `pgwork/check_network-shipD.json`。可用 `tools/ku-round17/check_network.py` 对照 D 的传输与等待证据 复算，无需再次访问网络。
