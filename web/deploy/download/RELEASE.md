# 公开版本下载目录交接

`prepare.py` 只在本地准备下载目录候选。它不会创建标签、发布版本、改语言或插件版本号、上传文件、登录云端或切换线上 Worker。当前镜像授权仅覆盖已公开的稳定版。新版本的发布、官网版本数据切换和上线均需另行授权。

## 输入

- 使用已批准的版本号和完整源提交，版本号不带 `v`。
- `METADATA` 包含从 `https://api.github.com/repos/fengyanweb/ku/releases/latest` 保存的 `github-latest.json` 及从同一仓库 `git/ref/tags/v<版本号>` 保存的 `gh-tag.json`。正式操作前从 GitHub 重新取得公开记录。
- `ASSETS` 是该 Release 未重新打包的完整正式附件目录。
- `TOOL` 指向发货工具仓库里经过审核的 `scripts/ku_mirror.py`。分开检出时指定该文件的绝对路径。生成器按 SHA-256 绑定校验工具。审核新版工具及回归之前不要更改绑定。
- `OUT` 使用源码树外尚不存在的目录。不要放在部署目录或网站静态资源目录。

## 本地生成与复核

从官网仓库根目录运行。以下参数用于复核已发布的 0.0.21，省略 `--output` 只打印候选收据。

```sh
V=0.0.21
COMMIT=249dbaac7c057cfd22ebf2f9b23f6e9681d44592
python3 -IB web/deploy/download/prepare.py "$V" "$COMMIT" \
  --release-tool "$TOOL" --metadata "$METADATA" --assets "$ASSETS" --output "$OUT"
python3 -IB web/deploy/download/prepare_test.py --release-tool "$TOOL"
```

脚本核对固定仓库、正式发布状态、标签提交、文件来源、大小、SHA-256、SHA256SUMS 和四份 SDK manifest。只允许 macOS ARM64、Linux x64 GNU、Windows x64 MSVC 及 Windows x64 GNU 的归档与文件清单、校验文件，以及可选的同版本正式 `ku-language` VSIX。未知附件和非正式版本都会被拒绝。离线输入只能核对保存的证据，不能证明下载源当前在线。

- `receipt.json` 记录版本、提交、发布记录 ID、附件及新旧源码哈希。对 0.0.21 原始输入，Worker 与组件的前后哈希应分别相同。
- `candidate/worker.mjs` 保留原目录并追加新条目。桥接仅匹配已知版本和文件的 GitHub 正式下载地址。静态安装页更新期间，新旧 HTML 可各自保留正确的版本。
- `candidate/Downloads.astro` 保留三行主表和折叠的 Windows GNU。只有包后缀实际改变时才需要同步这一文件。它继续从网站统一版本数据取值。
- `previous/` 保存旧 Worker、下载组件和版本数据。保留该目录和收据。不要把整个输出目录上传到网站。

## 正式切换与回退

只有取得对应版本的正式授权后，才能按以下顺序操作。

1. 用发货端 `ku_mirror.py sync` 重新核对 GitHub 公开状态并启用镜像。确认四个包、清单、SHA256SUMS 与下载探测路径 `/ku/available/v<版本>/<文件名>/status` 已按正式目录服务。探测应返回对应文件长度。若镜像未就绪，主站会回退 GitHub。
2. 将线上实际活动版本 ID 和 Worker 内容摘要一起归档。比对 `previous/`，发现线上版本有其他变更时先合并并重新生成候选。复核候选路由及新旧安装页后，按现有部署方式只更新下载 Worker。
3. 网站发布时再按既有流程处理统一版本数据、历史文档和生产构建。若收据的 `requires_separate_site_release` 为真，单独切换 Worker 不会升级官网推荐版本。只同步经批准的源码，并在 Git 中保存已采用的 Worker，作为下次生成输入。
4. 实测中英文安装页、境内与境外跳转、旧版本、备用来源、真实下载摘要与续传。回退时先恢复旧静态入口，再恢复已留存的活动 Worker 版本。镜像首页使用独立的 `ku_mirror.py rollback` 回切，保留历史安装包。
