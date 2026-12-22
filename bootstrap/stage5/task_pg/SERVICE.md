# 可选的异步 PG 生成器

原有查询块和 GET 前置逻辑仍按 README.md 使用 build.sh、src、entries/get.ku 和 tests。这里新增两个可独立构建的 Ku 入口。async 输出无 main 的异步处理函数片段，service 输出含入口及同步路由的完整 C 源。两者都从当前目录的 declared.ir 读取声明树，使用当前目录下的 runtime 模板。只有显式构建或调用这两个入口时才需要对应的组件。

## 校验与暂存

在 task_pg 目录操作，保留同一版本 Stage5 下的 driver、task_http、copy_http.py、sync-http.in。可通过 --stage5 指定它们所在的目录。以下示例使用绝对路径变量 STAGE5、KU_REPO 和已有的空工作目录 OUT。SEAL 来自经审核的 project.json 摘要。校验时不向源目录写缓存。构建输出应放在源树以外。

```sh
python3 -B prepare.py --stage5 "$STAGE5" --seal "$SEAL"
python3 -B prepare.py --stage5 "$STAGE5" --seal "$SEAL" --profile service --out "$OUT/service-project"
python3 -B prepare.py --stage5 "$STAGE5" --seal "$SEAL" --profile async --out "$OUT/async-project"
```

默认校验源文件、原回归、共享模块、导入名称、可达性、合并关系和最终文件摘要。源码列表来自 project.json。共享文件按相对路径及摘要选取，不按同名自动替换。async 入口保持 59 个模块。service 入口将 69 个模块中的三组单一使用方实现片段合并为 64 个模块，保留原有名称、大小及词法上限检查。合并在内存中完成。项目锁包含合并前后的文件清单及替换摘要。外部 --seal 用来与已审核版本比较，省略时只检查内部一致性。

## 静态运行库

KU_REPO 指向包含完整匹配库源码的 Ku 仓库。重建时需要已有的 task_http 提取脚本和库源码，不会启动编译器、连接数据库或读取用户应用。已安装的运行库可以通过 --check-runtime 直接核对，无需再提取。

```sh
python3 -B prepare.py --stage5 "$STAGE5" --seal "$SEAL" --rebuild-runtime "$KU_REPO" --out "$OUT/runtime"
python3 -B prepare.py --stage5 "$STAGE5" --seal "$SEAL" --check-runtime "$OUT/runtime"
```

运行库必须包括完整 pg-runtime.json 和清单所列文件。host/unicode-space.h 是经单独摘要校验的 Unicode 空白表，host/sources.sha256 锁定 PG 库来源。host/pack.py 与 Stage5 的 HTTP 提取器共同重建静态模板。应用专用的帧、回调、路由、入口由 Ku 生成器产生。

## 显式构建

传入可执行的 KU_STAGE5 和 CC 绝对路径。每次输出目录必须不存在。build_service.sh 自行暂存对应工程，不读取上一步的临时工程。

```sh
sh build_service.sh "$KU_STAGE5" "$CC" "$OUT/full" service "$STAGE5" "$SEAL"
sh build_service.sh "$KU_STAGE5" "$CC" "$OUT/isolated" async "$STAGE5" "$SEAL"
```

将对应版本 ku-flow 生成的 declared.ir 放进 OUT，确认其与源码同源，再生成 C。C 编译时用 -isystem 指向上述 runtime，按目标 SDK 的正式参数链接 libpq、线程库和系统库。

```sh
(cd "$OUT" && ./full/service-emit > service.c)
(cd "$OUT" && ./isolated/async-emit > generated.inc)
```

这些入口仅覆盖当前已受约束的声明树和 Task ABI。静态校验不等于安装验收、超时清理回归、实际 PG 查询、网络服务测试或其他平台验证。更新源码或运行库必须重新审核摘要，重新构建受影响的生成器及下游程序。没有数据库变更。

## 异步处理器与取消回归

使用此源码构建的 async-emit、同一安装中的 ku-flow、已校验运行库和原工程执行下列命令。输出路径必须是尚不存在的新目录。测试使用外部驱动和真实任务帧，无需数据库或网络监听。缺少工作池时应拒绝操作并释放资源。

```sh
python3 -B tests/verify_async.py --emitter "$OUT/isolated/async-emit" --flow "$FLOW" \
  --source "$KU_REPO/examples/http_pg_async.ku" --runtime "$OUT/runtime" \
  --libpq "$LIBPQ" --cc "$CC" --out "$OUT/async-tests"
```

此测试校验原始程序、声明树、生成 C 和运行库，覆盖 9 项路由与回收场景、超时已到、缩短期限、先收到清理回执和子任务自身超时。验证子任务身份、所有权交接、等待状态与最终回收。
