# HTTP + PostgreSQL 任务清单

需要 Ku 0.0.21 的 CLI 和匹配 SDK、目标平台的 PostgreSQL `libpq` 及用于建表的 `psql`。默认 native 构建还需要 C 编译器。把 `http_pg_async.ku`、`http_pg_schema.sql` 和本说明复制到空目录。两个任务路由由具名异步 handler 处理，共用启动时创建的 PostgreSQL 连接池。需要数据库信息页面时，再复制 `http_pg_frontend.html`。运行同步示例可将下面命令的源码文件换成 `http_pg.ku`，沿用同一张表。

## 启动

选一个专用开发库，用其中允许建表和读写的账号。下面的连接参数是示例，请换成你的开发库。密码可以交给 PostgreSQL 的密码文件，避免出现在命令历史中。

```sh
export KU_TASKS_DSN='host=127.0.0.1 port=5432 dbname=ku_dev user=ku_dev'
umask 077
printf '%s\n' "$KU_TASKS_DSN" > db.conn
printf '%s\n' '127.0.0.1:8090' > http.addr
psql -X -v ON_ERROR_STOP=1 -d "$KU_TASKS_DSN" -f http_pg_schema.sql
libpq=libpq.so
if [ "$(uname -s)" = Darwin ]; then libpq=libpq.dylib; fi
mkdir -p .ku-pg-link
ln -s "$(pg_config --libdir)/$libpq" ".ku-pg-link/$libpq"
KU_PG_LIB="$PWD/.ku-pg-link" ku build --release http_pg_async.ku -o task-list && ./task-list
```

`db.conn` 和 `http.addr` 放在可执行文件旁边。修改 `http.addr` 即可换端口。服务直接监听该地址，建表由上面的 `psql` 命令显式完成。

`KU_PG_LIB` 是 native 构建必需的链接库目录，需使用包含匹配共享库或导入库的小型绝对目录。上面的命令从 PostgreSQL 客户端开发库建立链接。Windows 使用 PowerShell 7 写入 UTF-8 配置。MSVC 使用 `libpq.lib`，MinGW GNU 使用 `libpq.dll.a`，运行时请让 Windows 找到与导入库匹配的 DLL。

```powershell
$env:KU_TASKS_DSN = 'host=127.0.0.1 port=5432 dbname=ku_dev user=ku_dev'
$env:KU_TASKS_DSN | Set-Content -Encoding utf8NoBOM db.conn
'127.0.0.1:8090' | Set-Content -Encoding utf8NoBOM http.addr
psql -X -v ON_ERROR_STOP=1 -d $env:KU_TASKS_DSN -f http_pg_schema.sql
$env:KU_PG_LIB = '<包含匹配目标导入库的绝对目录>'
ku build --release http_pg_async.ku -o task-list.exe && .\task-list.exe
```

### 显式 Runner

同样准备 `db.conn`、`http.addr` 并执行建表 SQL。Runner 按构建时的源码目录读取配置。`KU_PG_RUNTIME_DIR` 供 Runner 进程和 `ku run` 在运行时加载 libpq，动态库可由系统找到时可以省略。macOS 或 Linux 可以用 `pg_config` 找到目录。

```sh
export KU_PG_RUNTIME_DIR="$(pg_config --libdir)"
ku build --release --backend runner http_pg_async.ku -o task-list-runner && ./task-list-runner
```

Windows 使用 PostgreSQL 动态库的实际绝对目录。

```powershell
$env:KU_PG_RUNTIME_DIR = '<包含 libpq.dll 及其依赖的目录>'
ku build --release --backend runner http_pg_async.ku -o task-list-runner.exe && .\task-list-runner.exe
```

普通查询和 [类型化单行查询](../docs/pg-typed.md) 都可在同步代码或 Task 中调用。先在同步启动代码里创建 `pg.client`，再把它交给异步 handler。

## 创建和查询

```sh
curl -i -X POST http://127.0.0.1:8090/tasks \
  -H 'Content-Type: application/json' \
  --data-binary '{"title":"整理任务🙂"}'
curl -i http://127.0.0.1:8090/tasks/1
```

创建返回 `201` 和数据库生成的 `id`、`title`。用实际返回的 ID 替换查询命令中的 `1`。查询成功返回 `200`。标题缺失、类型错误或 ID 非法返回 `400`，找不到合法 ID 返回 `404`，数据库请求失败返回 `503`。

重启 Ku 服务时沿用同一个开发库，已有记录仍可查询。已有示例库请先重新执行一次上面的 `http_pg_schema.sql`，再启动新服务。迁移保留原任务，新增可空的 `request_id` 列和唯一索引。迁移会锁表，已有数据的示例库请安排维护窗口。若需回退服务，旧版可以继续用迁移后的表。

### 异步示例的写请求超时后怎么重试

客户端断开或超时后，数据库可能已经提交。客户端在第一次发送前为**这次创建**生成一个 UUID，连同标题保存下来。未收到结果时，用同一个 `request_id` 和相同标题重试。新任务才生成新的请求标识。

```sh
# 开始一条新任务时执行一次。重试时保留 REQUEST_ID，只重跑 curl。
REQUEST_ID=$(uuidgen)
curl -i -X POST http://127.0.0.1:8090/tasks \
  -H 'Content-Type: application/json' \
  --data-binary "{\"request_id\":\"$REQUEST_ID\",\"title\":\"整理任务🙂\"}"
```

- 首次创建返回 `201`。同一 `request_id` 和标题重试返回 `200`，正文是原任务的 `id` 和 `title`。
- 同一 `request_id` 配上不同标题返回 `409 request_id_conflict`，原任务保持不变。标识必须是 1–128 字节的字符串，不含 NUL。省略 `request_id` 时保留原来的创建逻辑，每次请求都可能新增一条任务。
- PostgreSQL 唯一索引保证并发请求不会各插一条。服务对单次请求最多发起一次参数化 `INSERT`，冲突时查询已有任务。生产多用户服务应把请求标识绑定到已认证的调用方。

## 私有库验证

从仓库运行以下定向验证。它只使用自己启动的临时 PostgreSQL，跑完会排空 Ku 服务、关闭数据库并清理临时目录。

```sh
python3 -B tests/acceptance/http_pg_lifecycle.py --tasks-example --tasks-async \
  --ku "$(command -v ku)" --output /tmp/ku-tasks-verification.json
```

加上 `--tasks-backend all` 可逐一验证默认 native、显式 Runner 和 `ku run`。也可以用 `--typed-example` 单独验证类型化查询的三个入口。
