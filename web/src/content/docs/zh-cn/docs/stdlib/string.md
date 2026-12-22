---
title: 字符串
description: Unicode 文本长度、查找、切片、转换及后端支持。
kuVersion: '0.0.22'
verifiedAt: '2026-12-22'
sources: ['src/stdlib/string.rs', 'src/stdlib/metadata.rs', 'docs/syntax.md']
sidebar:
  order: 1
---

字符串函数用于检查 UTF-8 文本或生成新字符串。只读检查后原值仍可使用。模块形式 `string.len(text)` 与方法形式 `text.len()` 调用同一操作。

## 导入

```ku
import string from "std.string"
```

只有使用 `string` 模块名时才需要这一具名导入；仅使用实例方法不需要导入。Ku 会报告未使用的具名导入。

## 接口参考

以下是文档签名；返回类型中的 `!` 表示 Result，可用 `?` 传播错误。

| 函数                                         | 返回     | 含义                                           |
| -------------------------------------------- | -------- | ---------------------------------------------- |
| `string.len(text:str)`                       | `int`    | Unicode 标量数量。                             |
| `string.byte_len(text:str)`                  | `int`    | UTF-8 字节数。                                 |
| `string.chars(text:str)`                     | `[str]`  | 按 Unicode 标量拆成可独立使用的字符串。        |
| `string.contains(text:str, needle:str)`      | `bool`   | 精确子串查找。                                 |
| `string.starts_with(text:str, prefix:str)`   | `bool`   | 精确前缀判断。                                 |
| `string.ends_with(text:str, suffix:str)`     | `bool`   | 精确后缀判断。                                 |
| `string.slice(text:str, start:int, end:int)` | `str!`   | 按标量下标取半开区间 `[start, end)`。          |
| `string.replace(text:str, from:str, to:str)` | `str`    | 替换所有匹配项。                               |
| `string.trim(text:str)`                      | `str`    | 删除两端空白。                                 |
| `string.index_of(text:str, part:str)`        | `int`    | 首次匹配处的 Unicode 标量索引，未找到返回 -1。 |
| `string.split(text:str, sep:str)`            | `[str]`  | 按字面分隔符拆分，保留空字段。                 |
| `string.lines(text:str)`                     | `[str]`  | 按行拆分，去掉行终止符。                       |
| `string.parse_int(text:str)`                 | `int!`   | 将文本转换为整数。                             |
| `string.parse_float(text:str)`               | `float!` | 将文本转换为有限的双精度浮点数。               |
| `string.lower(text:str)`                     | `str`    | 返回小写文本。                                 |
| `string.upper(text:str)`                     | `str`    | 返回大写文本。                                 |

长度统计 Unicode 标量，不是视觉字素；组合 emoji 或带组合附加符的字符可能计为多个。切片下标不是字节偏移。负下标、`start > end` 或结束位置越界，返回 `string/slice_error`。

## 完整示例

保存为 `strings.ku`，使用 `ku run strings.ku`；或使用 `ku build --backend c -o strings strings.ku` 编译后运行。

```ku
import string from "std.string"

fn main(): null! {
    text = "中😀 Ku"
    println(string.len(text))
    println(text.byte_len())
    println(text.contains("Ku"))
    println(text.slice(0, 2)?)
    letters = text.chars()
    println(letters[1])
    println(text)
    try {
        text.slice(9, 10)?
    } catch (error) {
        println(error.code)
    }
    return ok(null)
}
```

```text
5
10
true
中😀
😀
中😀 Ku
slice_error
```

## 后端支持

异步函数可以调用 `trim`、`split` 和 `join`。用 `parse_float()?` 转换数值，失败时传播错误。[字符串与异步示例](/zh-cn/docs/local-tools/)
