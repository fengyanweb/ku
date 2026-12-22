# 可选的 HTTP 与 PostgreSQL 编译入口

本目录仅用于组装独立开发版。输入为原始 Stage5 驱动、已审核的 Ku 服务生成器、运行库和目标平台的 libpq。暂存时将适配逻辑写入驱动副本。原驱动、已安装的 SDK 和日常命令均保持原样。安装后的编译路径只需本代 Ku 工具和原生工具链。

## 从源码构建的组件组装

按相邻 task_pg/SERVICE.md 构建 service 和 runtime。使用真实绝对路径，OUT 为新目录，父目录必须存在。BUILD 是 build_service.sh 的输出目录，内含 project 和 service-emit。STAGE5 指向同一份 bootstrap/stage5 源码。PROJECT_SHA、EMITTER_SHA 和 LIB_SHA 分别取自已核对的 project.json、service-emit 和 libpq 文件。

```sh
python3 -B prepare.py --service-build "$BUILD" \
  --project-lock "$STAGE5/task_pg/project.json" --project-sha "$PROJECT_SHA" \
  --runtime "$RUNTIME" --emitter-sha "$EMITTER_SHA" \
  --driver "$STAGE5/driver" --lib "$LIBPQ" --lib-sha "$LIB_SHA" --out "$OUT"
```

该入口核对完整服务项目、共享文件、运行库清单和两个二进制文件的摘要。可额外提供 `--receipt "$RECEIPT" --seal "$SEAL"` 复用之前验证过的服务身份。收据中的生成器、运行库和 libpq 必须与当前输入一致。没有旧收据时，manifest.json 只记录本次组装身份。

## 复用旧验证目录

ARCHIVE 必须包含 receipt.json、pg-emit、service.c、service、pg-runtime.json 和 runtime 目录，SEAL 为 receipt.json 的已验 SHA-256。

```sh
python3 -B prepare.py --build "$ARCHIVE" --seal "$SEAL" \
  --driver "$STAGE5/driver" --lib "$LIBPQ" --out "$OUT"
```

## 使用

脚本输出 manifest.json 的 SHA-256。用上代驱动从暂存项目构建新入口，在同一套工具的独立副本中配套放置 task-pg。下面的 BIN 指向上代 ku-stage5，IMAGE 为已经准备好 core、runtime 和其他工具的独立目录，尚不存在 bin/ku-stage5 和 bootstrap/stage5/runtime/task-pg。

```sh
(cd "$OUT/driver" && "$BIN" build src/main.ku --root . --cc "$CC" -o "$IMAGE/bin/ku-stage5")
test ! -e "$IMAGE/bootstrap/stage5/runtime/task-pg" &&
  cp -R "$OUT/task-pg" "$IMAGE/bootstrap/stage5/runtime/task-pg"
```

此入口目前覆盖已验证的单模块异步 PG 服务形态。只有命中相应声明的项目才调用服务生成器、检查其模板并链接 libpq。libpq 的实际绝对路径和摘要在组装时绑定，搬到不同的库环境须重新组装。组装动作本身不会启动数据库，也不代表目标平台已通过应用运行验证。
