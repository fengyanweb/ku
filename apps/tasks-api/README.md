# Tasks API

单用户、本机运行的任务服务，沿用 `examples/http_pg_async.ku` 的具名异步 HTTP handler 和有界 PostgreSQL 连接池。新项目用独立 schema，原示例表和前端均不参与。服务只接受配置为 `127.0.0.1:端口` 的监听地址，没有用户登录或租户隔离，勿直接对公网开放。

## 一条命令复验

需要 Ku 0.0.21 和匹配的本机 SDK、C 编译器、Python 3.9+、PostgreSQL 17 开发库及服务工具。以普通用户在本项目目录执行。此脚本适用于 macOS / Linux，自行建立临时私库，无需已有账号或配置。

```sh
python3 -IB tests/acceptance.py --ku "$(command -v ku)" --pg-config "$(command -v pg_config)"
```

脚本按顺序执行静态检查、原生 release 构建、移走二进制并删除临时源码、启动仅监听回环的临时 PostgreSQL 及非管理员应用账号、HTTP 和 SQL 验证、带令牌 drain 与清理。只复制本项目的源码、清单和建表脚本。连接参数、服务口令和控制令牌均由测试生成。可用 `--scratch` 指定临时目录的父目录。

## 本机启动

首次部署准备空的专用 UTF-8 数据库和两个角色。用独立的 schema 所有者运行一次 `001_schema.sql`，再授权给已有的非超级用户应用角色。以下以 `tasks_writer` 为例。应用角色无需建表、改表或删除回执的权限。

```sh
psql -X -v ON_ERROR_STOP=1 -d "$TASKS_OWNER_DSN" -f 001_schema.sql
```

```sql
GRANT USAGE ON SCHEMA tasks_api TO tasks_writer;
GRANT SELECT, INSERT ON tasks_api.receipts TO tasks_writer;
GRANT SELECT, INSERT, UPDATE, DELETE ON tasks_api.tasks TO tasks_writer;
```

按实际资源为应用账号设置连接限额与语句期限。私库验证中使用 6 个连接、语句期限 2500 毫秒。数据库端的限额应覆盖客户端刚断开但服务端尚未结束的查询。

```sh
umask 077
mkdir -p .ku/lib .ku/service
lib=libpq.so
if [ "$(uname -s)" = Darwin ]; then lib=libpq.dylib; fi
ln -sf "$(pg_config --libdir)/$lib" ".ku/lib/$lib"
ku check
KU_PG_LIB="$PWD/.ku/lib" ku build --backend c --release -o src/tasks-api
mv src/tasks-api .ku/service/tasks-api
printf '%s\n' "${TASKS_DSN:?Provide a dedicated application DSN}" > .ku/service/db.conn
printf '%s\n' '127.0.0.1:8090' > .ku/service/http.addr
chmod 600 .ku/service/db.conn
.ku/service/tasks-api
```

`TASKS_DSN` 使用 libpq 连接串，密码可交给权限受限的 PostgreSQL 密码文件。不要提交本地配置。部署目录只需新二进制、私有 `db.conn` 和 `http.addr`，目标系统需可加载匹配的 libpq。升级代码需重建并重启服务。若分配 Ku 管理接口，给进程设置随机的 `KU_SERVICE_CONTROL_TOKEN`，不要与业务调用方共享。

迁移在事务中创建 `tasks_api.receipts` 和 `tasks_api.tasks`。已存在同名 schema 时会失败，避免误改已有对象。只涉及新对象的目录锁，没有旧表回填或业务索引重建。建表失败由事务回滚。应用回退时停服务、保留 schema、恢复上一可用二进制，首次试用可撤回上面的授权并保留数据。不提供自动删库操作。

## 调用

```sh
url=http://127.0.0.1:8090/tasks
key=$(uuidgen)
curl -i "$url" -H 'Content-Type: application/json' \
  --data-binary "{\"request_id\":\"$key\",\"title\":\"核对清单\",\"note\":null}"
curl -i "$url?limit=20&after=0"
```

| 请求 | 输入 | 成功 |
| --- | --- | --- |
| POST /tasks | title、request_id 必填，note 可省略 | 首次 201，原始回执重放 200 |
| GET /tasks | after 默认为 0，limit 默认为 20，范围 1–50 | 200，items 按 id 升序 |
| GET /tasks/{id} | 正整数 id | 200，当前任务 |
| PUT /tasks/{id} | 使用当前 version，完整替换 title 和 note | 200，version 加一 |
| DELETE /tasks/{id}?version=… | 使用当前 version | 204，空正文 |

任务含 `id`、`title`、`note`、`version`。下一页把本页末条 id 作为 after。缺失和空查询值沿用 Ku 的空字符串规则。每页是一次独立查询，并发提交期间没有跨页快照保证。title、request_id 分别为 1–800、1–128 UTF-8 字节，首字符不能是 ASCII 空格、水平制表、回车或换行。note 是最多 2000 字节的字符串，空字符串会保留，省略或传 null 都写入 SQL NULL。所有文本字段拒绝 NUL，HTTP 请求体最多 16384 字节。非法参数、缺失资源、版本或请求标识冲突分别返回 400、404、409，超限由 HTTP 层拒绝。

### 并发与恢复

- 同一创建操作首次发送前产生唯一 request_id 并保存原始内容。使用一条参数化写 CTE 原子插入回执和任务。若第二步失败，两行同时回滚。唯一键冲突后用独立快照读取原始回执，同键不同内容返回 409。业务身份只有此实例的单用户，不能跨用户共用幂等键空间。
- PUT 和 DELETE 在同一条 SQL 中判断版本并写入，避免先查后写覆盖。DELETE 会删任务，独立的创建回执保留原始标题、备注和标识，防止重试复活任务。回执会持续积累。需要彻底清除数据的场景必须先设计保留周期及过期后的重放规则。
- 连接池最多 4 个连接、8 个等待者，借用期限 300 毫秒，查询期限 1000 毫秒，handler 期限 2500 毫秒。池每次归还前执行严格的 `DISCARD ALL`，不显式关闭捕获中的 client。池拒绝跨多次 query 的显式事务，创建依靠单条写语句的隐式事务。
- 数据库异常对外只返回 503 和稳定错误码。超时或断连后有可能已经提交，`execution_unknown` 不能解释为回滚。服务不会自动重发写语句。POST 主动重试时沿用原标识和内容，PUT / DELETE 先 GET 核对当前状态。回执仅代表首次创建，查最新状态用 GET。

## 开发记录

- 原样例只提供创建和单条读取，直接复用其任务行做去重会在更新或删除后失去原始请求，故采用独立回执。分页依赖主键索引，单次返回至多 50 条，JSON 数组由 PostgreSQL 聚合，避免逐行往返或手拼用户字符串。
- Ku 路由中 HTTP DELETE 用 `app.del` 注册。当前用于验证的 0.0.21 CLI 允许部分程序通过 `ku check`，但原生异步构建仍有操作数和物理槽限制。把多处 `?` 所在的 JSON 解码与异常捕获分成两个函数，将有限的字符串判断放入同步纯计算函数，避免为每个失败点重复生成大段清理逻辑。异步路径没有直接使用该版本尚不支持的 `string.trim`。
- 原生 `std.fs` 的相对位置由构建输出目录到入口源码目录的相对路径决定。用 `-o src/tasks-api` 后移动成品，运行时才能从成品旁读取配置。首次从项目根直接输出时出现过 `fs/read_failed`，验收脚本专门覆盖了无源码启动。

### 指定配置目录

默认相对路径规则保持不变。搬移 Runner 时，使用绝对路径指定包含 `db.conn` 和 `http.addr` 的私有目录，避免依赖原源码位置。参数只传目录，连接信息留在受限文件中。

```sh
./tasks-api --config-dir "/absolute/path/to/config"
ku run -- --config-dir "/absolute/path/to/config"
```
