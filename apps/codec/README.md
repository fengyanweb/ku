# codec · 可选 Ku 文本编码库

将本目录复制到消费项目的 `codec/`，在项目根运行 `ku i ./codec`。保留项目的 `ku.mod`、`ku.lock` 和本地包源码。无需修改编译器、kit 或全局安装。依赖 Ku 原生 `std.bytes`，当前解释器执行会报错。请使用 `ku check --locked`、`ku build --locked --backend c --release -o example`，然后运行生成的程序。

```ku
import { Base64Encode, Base64Decode, HexEncode, HexDecode, PercentEncode, PercentDecode } from "@codec/text"

fn main(): null! {
    println(Base64Decode(Base64Encode("整理🙂")?)?)
    println(HexDecode(HexEncode("Ku")?)?)
    println(PercentDecode(PercentEncode("a+b / 教案")?)?)
    return ok(null)
}
```

六个函数接受一个拥有所有权的 `str`，返回 `str!`。后续还需使用原字符串时传入 `.clone()`。空文本与嵌入的 NUL 可往返。解码结果必须是有效 UTF-8，任意二进制请直接使用字节接口。格式、长度或 UTF-8 校验失败时返回错误，使用 `?` 传播或在调用端捕获。

| 函数 | 行为 | 编码文本上限 |
| --- | --- | --- |
| Base64Encode / Base64Decode | 标准字母表，要求正确的尾部补位并检查闲置位，拒绝空白和 URL-safe 字母表 | 87384 字节 |
| HexEncode / HexDecode | 输出大写，输入接受大小写，拒绝奇数长度、前缀和分隔符 | 131072 字节 |
| PercentEncode / PercentDecode | URL 组件编码，仅保留 ASCII 字母、数字及 `-._~`，解码一次，保留原样的 `+` | 196608 字节 |

每次编码前及解码后原文上限均为 65536 字节。原生实现按字节顺序处理，输出整数数组按需扩容，时间与附加空间均为 O(n)。最终统一转换为字节再校验 UTF-8。编码只改变文本表示形式。

从本包目录执行以下命令。测试在临时目录创建独立消费项目，使用 Python 标准库比对结果，覆盖边界、非法输入与解释器支持状态。

```sh
python3 -IB tests/acceptance.py --ku "$(command -v ku)"
```
