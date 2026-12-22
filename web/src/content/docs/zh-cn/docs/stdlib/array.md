---
title: 数组
description: 同类型数组、索引、映射及返回新数组的集合操作。
kuVersion: '0.0.22'
verifiedAt: '2026-12-22'
sources: ['src/stdlib/array.rs', 'src/stdlib/metadata.rs', 'docs/syntax.md']
sidebar:
  order: 2
---

数组保存同一种元素类型，类型写作 `[T]`，下标从 0 开始。需要把缺少元素作为可恢复错误处理时，使用 `try_get`。

如需筛选、查找索引、归约、配对或分组，可安装[集合源码包](https://github.com/fengyanweb/ku/tree/v0.0.22/apps/collections)，按需导入 `Filter`、`FindIndex`、`Reduce`、`Zip` 和 `GroupBy`。

## 导入

```ku
import array from "std.array"
```

仅使用实例方法时不需要导入模块。`map` 是实例方法，不提供 `array.map` 形式。

## 接口参考

| 函数或方法                             | 返回          | 含义                                                     |
| -------------------------------------- | ------------- | -------------------------------------------------------- |
| `array.len(values:[T])`                | `int`         | 元素数量。                                               |
| `array.is_empty(values:[T])`           | `bool`        | 是否为空。                                               |
| `array.try_get(values:[T], index:int)` | `T!`          | 独立拥有的元素值；越界返回 `array/index_out_of_bounds`。 |
| `array.push(values:[T], value:T)`      | `[T]`         | 返回末尾追加一个元素的新数组。                           |
| `array.concat(left:[T], right:[T])`    | `[T]`         | 返回合并后的新数组。                                     |
| `array.join(values:[str], sep:str)`    | `str`         | 在相邻字符串之间插入分隔符。                             |
| `array.first(values:[T])`              | `T` 或 `null` | 首元素，空数组返回 null。                                |
| `array.last(values:[T])`               | `T` 或 `null` | 尾元素，空数组返回 null。                                |
| `values.map(mapper)`                   | `[U]`         | 按顺序调用函数值，收集返回值。                           |

`push` 和 `concat` 不原地修改输入，但会生成新数组，可能复制元素和分配内存。普通 `values[index]` 越界属于运行时失败；`try_get` 返回 Result，负下标也返回错误。

数据库、TCP client 等只能转移的资源句柄放入数组后，不能调用需要复制元素的方法；整个数组仍可以转移和释放。

## 完整示例

保存为 `arrays.ku`，执行 `ku run arrays.ku`；也可使用 `ku build --backend c -o arrays arrays.ku` 编译运行。

```ku
import array from "std.array"

fn main() {
    values = [1, 2, 3]
    extended = values.push(4)
    doubled = extended.map(x => x * 2)
    println(array.len(values))
    println(doubled[3])
    try {
        values.try_get(9)?
    } catch (error) {
        println(error.code)
    }
}
```

```text
3
8
index_out_of_bounds
```

`push` 后 `values` 仍有三个元素，`extended` 有四个。`mapper` 必须匹配元素类型，函数体遵循普通所有权和 Result 规则。

这里已知 `doubled` 有四个元素，所以直接使用 `doubled[3]`；下标不确定且需要处理越界时，使用 `try_get(index)?`。示例中的 `?` 在 `try` 内，错误由 `catch` 处理，因此 `main` 不需要返回 `null!`。

## 后端支持

`map` 的返回元素类型由回调结果决定。例如将整数映射为字符串后，可以在结果上调用 `join`。异步函数也支持部分映射回调，回调捕获仍须满足所有权规则。[映射与捕获示例](/zh-cn/docs/local-tools/)
