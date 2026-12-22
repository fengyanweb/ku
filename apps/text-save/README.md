# textsave · 已有文本的追加与替换

只在自己维护、可信且没有其他写入者的本地目录中使用。本包和 fileblock 分开安装。复制本目录的 ku.mod 与 src 到项目里的 textsave 子目录，然后执行 `"$KU" i ./textsave`。使用默认原生构建，搬移程序时带上同级 ku-runtime.d。

```ku
import { AppendText, ReplaceText } from "@textsave/save"

fn update(&log: str, &report: str, &summary: str): null! {
    AppendText(log, "统计完成\n")?
    return ReplaceText(report, summary)
}
```

- 传入普通文件的绝对路径和至多 1000000 字节的 UTF-8 文本。两个参数均借用，C 字符串桥接不接受内嵌 NUL。拒绝不存在的目标、目录、末级链接、多硬链接和只读目标。新建时用 fs.write_new。Windows 使用本地盘符绝对路径。
- AppendText 直接追加，不补换行。写入异常有可能留下部分内容。先核对文件再决定是否重试。
- ReplaceText 在相同目录创建独占临时文件，成功写入、刷盘和关闭后使用 POSIX rename 或 Windows ReplaceFileW 替换。POSIX 仅限自己拥有的文件，新文件默认仅当前用户可读写。旧文件的权限、所有者、扩展属性和 ACL 不承诺保留。打开着的旧描述符仍能读旧内容。没有多文件事务、跨进程写入仲裁或断电恢复保证。不可用于共享写入目录或权限敏感的配置。
- 在此目录执行 `python3 -IB tests/verify.py "$KU"`，只访问测试生成的临时文件。Windows 行为仍须实机确认。
