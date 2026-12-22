# collections · 可选 Ku 泛型数组包

不需要外部依赖。将本包的 ku.mod 和 src 放在调用方项目内的 vendor/collections，执行 `"$KU" i ./vendor/collections`。使用支持泛型函数特化和同步借用回调的 KU-DEV-05。

```ku
import { FilterIndices, Reduce, GroupBy } from "@collections/array"

fn total(sum: int, &n: int): int { return sum + n }
fn kind(&n: int): str {
    if (n < 0) return "退款"
    return "收入"
}

fn main(): null! {
    amounts = [7, -2, 5]
    minimum = 5
    accepted = (&n: int): bool => n >= minimum
    println(json.encode(FilterIndices(amounts, accepted))?)
    println(Reduce(amounts, 0, total))
    println(json.encode(GroupBy(amounts, kind)?)?)
    return ok(null)
}
```

结果为下标 [0,2]、合计 10，以及收入 [0,2] 和退款 [1] 两组。原数组保持可用。

| API | 行为 |
|---|---|
| Filter、FilterIndices | 按原顺序返回符合谓词的元素或下标。需要避免复制大对象时使用下标。 |
| FindIndex、Any、All | 从左到右短路。没找到返回 -1。空输入下 Any 返回 false，All 返回 true。 |
| Reduce、TryReduce | 从 seed 开始左折叠。累加值按所有权传给回调，元素按借用传入。空输入返回 seed。TryReduce 遇到第一个错误即返回 Err。 |
| Take、Skip | 分别取前 n 个或跳过前 n 个，超过长度时截到边界，负数报错。 |
| Zip、ZipWith | Zip 返回同类型元素的二元数组。ZipWith 可以用异构输入和自定义结果。两者在长度不等时都报错，不会截断，也不会调用回调。 |
| GroupBy | 字符串键按首次出现顺序返回每组的 key 和 indices，组内下标保持升序。允许空字符串键。 |

所有输入数组与回调都按借用传入。同步谓词类型为 `fn(&T): bool`，不能隐式改成 `fn(T): bool`。Filter、Take、Skip、Zip 返回拥有型容器，需能复制所选元素。GroupBy 只保存键和位置，按下标链接同组成员，每个元素只调用一次取键函数。不同键很多时，对象查找的成本由运行时决定。本包不提供并行执行、异步回调或惰性迭代。逐元素转换沿用已有 map，整数排序和字符串去重见 [kit](../kit)。

## 稳定排序、查找与枚举

从 `@collections/order` 导入，原有 `@collections/array` 接口保持不变。以下示例先筛选再排序，排名相同的两个 7 保持输入顺序。

```ku
import { FilterIndices } from "@collections/array"
import { SortIndices, SortSubset, Find, Enumerate } from "@collections/order"

fn before(&a: int, &b: int): bool { return a > b }
fn positive(&v: int): bool { return v > 0 }
fn line(i: int, &v: int): str { return str(i) + "/" + str(v) }

fn main(): null! {
    values = [7, -2, 5, 7]
    println(json.encode(SortIndices(values, before))?)
    positions = FilterIndices(values, positive)
    println(json.encode(SortSubset(values, positions, before)?)?)
    println(Find(values, positive))
    println(json.encode(Enumerate(values, line))?)
    return ok(null)
}
```

完整顺序为 `[0,3,2,1]`，筛选后为 `[0,3,2]`。首个正数是 7，枚举结果为 `["0/7","1/-2","2/5","3/7"]`。

| 函数 | 契约 |
|---|---|
| SortIndices(values, less) | 返回稳定排序后的原数组下标，输入数组保持可用。比较器 `fn(&T, &T): bool` 表示第一个元素应严格排在第二个元素前。升序用小于，降序用大于，相等时两方向都返回 false。调用方需保证比较规则一致，浮点 NaN 需要显式约定顺序。 |
| SortSubset(values, positions, less)? | 消费下标数组，同值依照给定下标的先后顺序，允许重复。先验证所有下标，越界返回错误且不调用比较器。可以直接传 FilterIndices 的结果。需要保留 GroupBy 的分组时，传 `groups[i].indices.clone()` 只复制该组下标。 |
| Find(values, predicate) | 复用 FindIndex，第一次命中后立即停止。返回命中元素的独立副本，未命中返回 null。元素必须可复制。需要区分未找到和命中 null，或不希望复制记录时使用 FindIndex。 |
| Enumerate(values, project) | 依次调用 `fn(int, &T): R`，从零开始传入下标和只读元素，收集每个返回值。空数组不调用回调。 |

归并排序只操作下标，无递归。排序 k 个位置最多需要 O(k log k) 次比较和 O(k) 额外下标空间。不会为了排序复制整张记录表。同步比较器不返回 Result，需要先处理可能失败的取键步骤。

## 验证

在本包目录执行以下命令。verify.py 在包外临时目录中逐个检查、解释和原生编译测试入口，再建立独立项目。通过本地 path 安装后，对比解释器和原生程序的实际输出，使用调用方结构体、嵌套数组及捕获阈值的闭包，核对 129 个含重复值的下标与 Python 稳定排序结果，并检查错误所有权模式被拒绝。

```sh
python3 -IB verify.py "$KU"
```
