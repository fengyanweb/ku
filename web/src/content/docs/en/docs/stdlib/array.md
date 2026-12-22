---
title: Arrays
description: Typed arrays, lookup, mapping, and non-mutating collection operations.
kuVersion: '0.0.22'
verifiedAt: '2026-12-22'
sources: ['src/stdlib/array.rs', 'src/stdlib/metadata.rs', 'docs/syntax.md']
sidebar:
  order: 2
---

An array holds values of one element type, written `[T]`. Indices start at zero. Use `try_get` when a missing index should be a recoverable error.

For filtering, searching, reducing, pairing and grouping, install the [collections source package](https://github.com/fengyanweb/ku/tree/v0.0.22/apps/collections) and import `Filter`, `FindIndex`, `Reduce`, `Zip` or `GroupBy` as needed.

## Import

```ku
import array from "std.array"
```

The module name is optional when using methods only. `map` is an instance method rather than `array.map`.

## Reference

| Function or method                     | Returns       | Behavior                                                        |
| -------------------------------------- | ------------- | --------------------------------------------------------------- |
| `array.len(values:[T])`                | `int`         | Element count.                                                  |
| `array.is_empty(values:[T])`           | `bool`        | Whether the count is zero.                                      |
| `array.try_get(values:[T], index:int)` | `T!`          | Owned element value or `array/index_out_of_bounds`.             |
| `array.push(values:[T], value:T)`      | `[T]`         | A new array containing one additional element.                  |
| `array.concat(left:[T], right:[T])`    | `[T]`         | A new array containing both arrays.                             |
| `array.join(values:[str], sep:str)`    | `str`         | Insert the separator between adjacent strings.                  |
| `array.first(values:[T])`              | `T` or `null` | First element, or null for an empty array.                      |
| `array.last(values:[T])`               | `T` or `null` | Last element, or null for an empty array.                       |
| `values.map(mapper)`                   | `[U]`         | Apply a function value to each element and collect its results. |

`push` and `concat` do not modify their input arrays. They may copy elements and allocate a new array; they are not in-place append operations. A direct out-of-bounds `values[index]` is a runtime failure, whereas `try_get` returns a Result. Negative `try_get` indices also return an error.

Methods that copy elements cannot be used on arrays of move-only resource handles, including database and TCP clients. Such arrays can still be moved and released as a whole.

## Example

Save as `arrays.ku`, then run `ku run arrays.ku`. This example also compiles using `ku build --backend c -o arrays arrays.ku`.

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

`values` still contains three elements after `push`; `extended` contains four. `mapper` must match the element type, and normal ownership and Result rules apply inside it.

Here `doubled` is known to have four elements, so `doubled[3]` reads directly. Use `try_get(index)?` when an index may be invalid and you want to handle that error. The example handles its `?` inside `try/catch`, so `main` does not need a `null!` return type.

## Backend support

The callback determines the element type returned by `map`. Mapping integers to strings lets you call `join` on the result. Async functions support selected map callbacks under the usual ownership rules. [Mapping and capture examples](/en/docs/local-tools/)
