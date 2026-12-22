# Stage5 可选的结构化 HTTP 客户端编译器

## 工具和运行库

本目录中的 consumer 是完整 Ku 生成器源码。source.sha256 锁定项目描述、依赖锁、原生桥接源码和全部 Ku 模块。它保留与已审核工具一致的声明读取及类型模块。更新启动器时，不要自动将这些模块替换成当前驱动的副本。

在 bootstrap/stage5 目录执行下列命令。REPO 指向包含锁定标准库来源的 Ku 仓库，KU 是所选 SDK 的可执行文件，T 是新的私有工作目录。

~~~sh
python3 -B task_http/rebuild_runtime.py --repo "$REPO" --out "$T/runtime"
python3 -B copy_task_http.py --build-tool --ku "$KU" --runtime "$T/runtime" --out "$T/task-http"
python3 -B copy_task_http.py --verify "$T/task-http"
~~~

第一步使用同目录的 copy_http.py 与 sync-http.in，提取已锁定的通用 C 运行库。原生后端的文本模板由脚本直接读取。命令不下载依赖，不运行 cargo 或 rustc，也不接收用户应用。若已取得受信 Ku 生成器和配套桥接库，可将 --build-tool 替换为 --tool "$APPROVED_TOOL_DIRECTORY"。SDK 自带的 HTTP 客户端静态库位于 CLI 旁的 native-http/v1/aarch64-apple-darwin。重新生成的工具或库哈希不同会停止打包，需先复核来源和差异。

## 安装与移机

~~~sh
python3 -B install.py --verified "$VERIFIED" --ku "$KU" --out "$T/image" --task-http "$T/task-http"
python3 -B verify_task_http.py --stage "$T/image" --source "$CLIENT" --release
~~~

--verified 沿用原 Stage5 的核心代际验证目录。--task-http 明确指定可选组件，限定 arm64 macOS。在基线驱动中省去验证命令的 --release。验证使用私有迁移副本比较原始声明、C、入口和真实编译参数，检查库和生成器缺失时的拒绝行为，并链接一个普通程序。全程不执行目标程序。

发布时保留完整镜像、chain.json 与 sha256.json。组件位于 bootstrap/stage5/runtime/task-http，其 generator、ku-runtime.d/interop、runtime 及 sdk 必须同级移动。安装前核对工具、动态库、所有静态模板、SDK 清单、静态库和许可证。已有安装再打包时须明确指定要保留的组件。省略 --task-http 时只安装构建源码，不会从旧 runtime 自动带入二进制。

## 适用范围与成本

仅覆盖闭合的单模块程序、合法标准库导入、未遮蔽的命名空间和经检查的即时等待子集。有原生互操作标记的项目继续使用已有绑定逻辑。普通应用不加载生成器、不复制这些模板、不链接新增静态库。驱动仍包含小量分派判断。命中异步客户端时，每次检查、生成 IR、导出 C 或构建都要启动一次独立 Ku 工具，复制受信模板并核对摘要。构建还会检查并链接真实 SDK 库。未对用户编译耗时、吞吐或延迟作承诺。

## 身份记录

* 生成器源文件清单 SHA-256 为 36a1027f17386ee56455c2ed50f6db1572e8da14a9531a65e54fab506a82a35b。
* 生成器二进制 SHA-256 为 a6aafd9cdf6046578c0a457875668db35db72f1b9118523f131d48e42ad90f92。
* 原生桥接库 SHA-256 为 82d55145d6cfbcc803b98baaee6988baee808222194cc63cf3cff4418f53bbc7。
* 运行库模板清单 SHA-256 为 7fda906d078e9aaab3cb1582201660fff852bbed17da9292b218ad3d2de60b11。
* SDK 清单 SHA-256 为 41675666ca2c7751af9527bd06924254db1b434ea8e2cfd869069dbc50dbb632。
* HTTP 客户端归档 SHA-256 为 3b825d91bc3a929fd34c7f3f190663421e2e6572d5372ee3e48063e1db2ad514。

上述身份针对版本固定的生成器和组件。驱动与用户应用的摘要需要从本次实际构建记录中独立取得。

保留的 arm64 工具使用源码清单 a4ee2524cf373c996e60afd7828e95a52fc630bcadd0123ba685b1a8032d16a9。当前清单去掉了 src/http_async_names.ku 最后的一个空行。工具仍按二进制摘要核验。
