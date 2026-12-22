# Ku 国内静态镜像同步

发布维护者使用 `scripts/ku_mirror.py`。脚本只处理 `fengyanweb/ku` 已公开的正式 Release。它不会发布 GitHub 版本，也不会修改 DNS、Nginx、Cloudflare 或其他站点。操作按需触发，没有后台任务。

## 在发货机预览

使用 Python 3.6 或更新版本的 Unix 环境。将 GitHub REST 的 `repos/fengyanweb/ku/releases/latest` 和 `repos/fengyanweb/ku/git/ref/tags/v<版本>` 两份公开响应分别存为 `github-latest.json`、`gh-tag.json`。用已验收的完整提交和正式版本进行离线核对。

```sh
V=0.0.21
COMMIT=249dbaac7c057cfd22ebf2f9b23f6e9681d44592
python3 -IB scripts/ku_mirror.py plan "$V" "$COMMIT" --metadata "$RECEIPTS" --assets "$ASSETS"
```

`RECEIPTS` 是上述响应所在目录，`ASSETS` 是原始正式附件目录。只读取确定的发货文件，输出 SHA-256、字节数和文件名。预览无法启用站点。安装包、配套 manifest 与 SHA256SUMS 一起验证，若已公开同号正式 VSIX 也会核对。版本必须为三段数字。仅接收轻量提交标签、四个平台、已知归档格式和 `ku-full-sdk-distribution-v1` 清单。遇到新格式、额外附件、缺失 GitHub 摘要、预发布或目标冲突时先检查发货记录，不能跳过校验。

## 在下载服务器上同步

确认专用静态根目录为 `/www/wwwroot/kudl.baiduc.fun`。私有工作目录 `/www/backup/kudl-release` 必须在同一文件系统，由执行用户独占并设为 0700。不要在站点内放脚本或待发布文件。首次由维护者通过已授权的宝塔文件管理器将脚本置于私有目录。无需配置密钥或口令。

可以先将本地已核验的完整文件按原名上传到私有目录的 `inbox/v<版本>/`。只上传完成的文件需要保留正式文件名。使用宝塔终端，设置与发货机相同的 `V` 和 `COMMIT`，先执行预览。

```sh
cd /www/backup/kudl-release
python3 -IB ku_mirror.py sync "$V" "$COMMIT"
```

预览中的 `reuse` 表示已验证的暂存文件，`local` 表示可复用已上传文件，`fetch` 表示缺件。若正式目录已经完整，脚本核对原目录后直接沿用。预览不会上传、下载大附件或切换官网入口。

已上传全部缺件后执行以下命令。

```sh
python3 -IB ku_mirror.py sync "$V" "$COMMIT" --apply
```

也可由服务器直接从正式 GitHub Release 补齐缺件。只在需要时加入 `--fetch`。每次仅传输一个文件，读取速率约 128 KiB/s。网络中断后再次运行同一条命令，会先核对已有文件，再从私有 `.parts` 的已写字节位置请求剩余内容。服务端必须正确返回 206 和对应范围。若远端不支持续传，可改用完整的本地正式文件上传到 inbox。

```sh
python3 -IB ku_mirror.py sync "$V" "$COMMIT" --apply --fetch
```

工具从固定的 GitHub 公开 API 读取最新 Release 和标签，完全校验暂存内容后再次读回。启用时先原子移动整个版本目录至 `ku/releases/v<版本>/`，再原子替换首页。中断后旧首页仍可访问，再次执行会复用已验证的完整目录。首次操作已有手工部署时，脚本要求旧首页与管理模板一致，并从历史公开标签校验旧附件。遇到同名正式目录内容不符或存在其他文件时停止，原件不动。

## 验证与回退

1. 核对镜像首页、四个安装包、manifest 与 SHA256SUMS。分次下载并校验摘要，以一个包中途断开再续传验证文件完整性。
2. 将新正式版本加入主站已有的下载路由和稳定版数据。核对境内、境外、未知地区与备用地址。镜像成功不等于主站已切换。旧版目录保持可用。
3. 如需回退，把 `V` 和 `COMMIT` 设为旧版的真实值。先预览，再执行。

```sh
python3 -IB ku_mirror.py rollback "$V" "$COMMIT"
python3 -IB ku_mirror.py rollback "$V" "$COMMIT" --apply
```

回退依赖私有目录中保留的 `.approved.json` 记录及历史正式目录，离线核对后仅切回镜像首页。已公开目录不会被删除。若主站下载入口也已切换，需同时回退该次主站路由及稳定版数据。保留私有回退记录与首页备份。确认上线后仅清理本版本上传暂存的额外副本。

离线回归可在仓库根目录运行 `python3 -IB tests/support/ku_mirror_test.py`。测试仅访问临时目录，模拟 GitHub 响应，禁止发起网络请求。
