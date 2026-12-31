# 本地工具链与接口说明

本机 macOS ARM64 的研发套件。安装目录的 `RELEASE.json` 和 `ku doctor --backend llvm --json` 应同时指向同一套 SDK。验证使用独立的子进程环境，不需要更改用户配置。保留整个套件目录的相对结构。

在隔离目录中核实 CLI 版本、LLVM 后端及配套 SDK。离线检查示例 `tools/ku-round17/composition/main.ku` 后，先解释执行，再以 Release 档构建并直接运行产物。

调用方（`tools/ku-round17/composition/main.ku`）把清洗后的城市名用箭头连接，把闭包交给计算模块（`tools/ku-round17/composition/series.ku`）。相邻值上升 6 和 3，降幅不计，放大两倍得到 18。数组只读借用，返回后长度仍是 4。两次输出都应是以下三行。

```text
上海 → 杭州 → 绍兴
18
4
```

`ku run` 使用解释器。`build` 默认 LLVM。独立运行有外库的程序须保留同级 `ku-runtime.d` 和依赖的宿主。退出子 shell 后按原来方式调用 Ku 即可。对照上一轮时，明确选择十六轮的 ship16d 工具链。没有全局切换，没有数据库迁移。

## 网络与资源

收回执（`tools/ku-round17/composition/confirm.ku`）把同一份字节缓冲区写给本地对端两次，中间等一次回执。配合 composition.py（`tools/ku-round17/composition.py`）启动，由脚本临时分配端口和阻塞对端。单独运行该源文件没有服务端。跨等待仍受原有移动、借用与取消规则约束。

独立异步主函数可以创建并持有已支持的 PG 客户端。可见 原订单脚本（`tools/ku-round16/child_orders.py`）对比普通入口和 HTTP 服务。查询与归还仍受连接池预算和严格重置约束。连接与证书参数见 [PG](ku-round17-pg.md)、[TLS](ku-round17-tls.md)。不要将验证用的本地证书用于线上。

### listener.accept_upgrade

仅供本地同步解释执行的专用监听器。在不挂路由的 `http.server` 上调用 `bind`，取出监听器后调用 `listener.accept_upgrade`，传入路径、协议和毫秒超时值并传播错误。三个参数依次为 str、str、int。路径以 / 开头，不包含查询串。协议是非空 HTTP token，最长 128 字节。截止为 1–60000 毫秒，仍受服务的空闲、首部及写超时约束。调用消耗监听器，失败后也不能重用。

应发 GET，空请求体，不带查询，Connection 为 Upgrade，协议须匹配。成功写出 101 后取得 `client` 和 `prefix`。先把 prefix 的字节交给协议解码器，再从 client 补读不够的部分。结束后关闭客户端。完整用例（`tools/ku-round17/upgrade.ku`）复用独立的 `@wire/rpc` 包，由 测试脚本（`tools/ku-round17/upgrade.py`）在临时目录中装配。它不接管普通路由或 TLS 连接。异步、WASM、LLVM 不支持此入口。误用已消费的 listener 会报 E0901。

## 外部接口

使用 `ku i` 安装并保留锁文件。可读取项目中的 `ku_modules`、生成的桥接接口与相应语言的 API 元数据，核对导出、参数、错误、宿主和对象生命周期。动态 JS 的对象形状可能仍需对照上游文档。不要从模块已安装推断所有成员都可用。示例见 Axios 客户端（`tools/ku-round17/axios/client.ku`）、服务（`tools/ku-round17/axios/server.ku`）与[启动条件](ku-round17-interop.md)。

- C 的 const 字符指针不能证明上游不会持有它。即使返回类型由宏展开，也要核实函数名和头文件来源。只有在已经审核调用期借用时才声明对应导出项的 C 字符串借用关系。
- Go 标量 uint64 只在 Ku int 能表达的范围使用。负数在调用之前拒绝，过大返回值不能写入 int 结果槽。后者可能已执行过上游业务，不要盲目重试。多返回和集合不会据此自动获得无符号整数支持。
- Rust 对明确未在目标平台启用的成员跳过绑定，不能证明的条件继续检查。C++ 的具体调用探针只接受编译器能证明的候选。复杂泛型、可写指针、资源所有权和回调寿命都可能仍需声明或适配器。

命令行 `ku run --help` 提供移交说明。编辑器更新仅在本地源码和隔离宿主中，未更改日常扩展。
