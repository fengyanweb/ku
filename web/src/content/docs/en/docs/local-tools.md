---
title: 'Building local tools and asynchronous services in Ku'
description: 'Work with command-line arguments, JSON, collections, files and asynchronous tasks in runnable Ku examples.'
kuVersion: '0.0.22'
verifiedAt: '2026-12-22'
sources:
  - 'apps/devtools/README.md'
  - 'apps/stats'
  - 'apps/collections'
  - 'apps/subtool'
  - 'apps/tasks-api'
  - 'apps/csv-report'
  - 'apps/file-organizer'
---

Use the Ku 0.0.22 CLI and matching SDK. Native builds require a C compiler for the target platform. Explicit Runner builds also require a Rust toolchain matching the SDK.

## Text and arrays

Save this program as `strings.ku`. Running `ku run strings.ku` prints `订单` and `1 / 2 / 3` on separate lines.

<!-- strings.ku -->

```ku
fn Identity<T>(x: T): T { return x }

fn label(value: str | int): str { return str(value) }

fn main() {
    title = Identity("  订 单  ").trim()
    println(title.split(" ").join(""))
    ids = [1, 2, 3]
    labels = ids.map(fn(id: int): str { return label(id) })
    println(labels.join(" / "))
}
```

The argument determines the type parameter of `Identity`. The union in `label` accepts strings and integers and rejects booleans. The `map` callback returns strings, so you can call `join` on the result. The literal separator in `split` preserves empty fields. The `trim` method removes surrounding whitespace and leaves interior spaces intact.

## Files and command-line arguments

Create a UTF-8 file named `中文 样本.txt` containing 你好 followed by a single LF. Save the program as `files.ku` and run `ku run files.ku -- "中文 样本.txt"`. The file contains 7 bytes. Trimming the newline leaves 2 Unicode scalars. A combined character or emoji may contain multiple scalars.

<!-- files.ku -->

```ku
import { cli, fs } from "std"

fn main(): null! {
    args = cli.args()?
    if (args.len() != 1) fail "expected one path"
    text = fs.read(args[0])?
    println(fs.size(args[0])?)
    println(text.trim().len())
    return ok(null)
}
```

Read `cli.args()?` in a synchronous entry point and pass the values you need to tasks. Arguments after `--` retain their order and exclude the program name. Use `fs.read` for text that fits in memory. The `fs.write_new`, `fs.copy_new` and `fs.move_new` functions reject an existing destination.

## Read JSON from standard input

Save this as `orders.ku` and run `ku run orders.ku`. Enter `{"name":"  茶  "}` on one line and press Return. The program prints `茶`.

<!-- orders.ku -->

```ku
import json from "std.json"

fn main(): null! {
    line = input("")?
    order = json.decode(line)?
    name = order["name"]?.as_str()?
    println(name.trim())
    return ok(null)
}
```

`input("")` reads a line without a prompt. `json.decode` parses the text and `as_str()` checks the field type. The `?` operator propagates errors for invalid JSON, a missing `name` field or the wrong field type.

## Asynchronous results and errors

Save this program as `async.ku` and run `ku run async.ku`. It prints `4.25`.

<!-- async.ku -->

```ku
async fn amount(raw: str): float! {
    parts = raw.trim().split(",")
    if (parts.len() != 2) fail "expected name,amount"
    return parts[1].trim().parse_float()
}

async fn main(): null! {
    price = (await amount("米, 4.25"))?
    println(price)
    return ok(null)
}
```

Calling the asynchronous function creates a single-use Task. The `await` expression retrieves its result and `?` propagates a failure to the caller. A wrong field count produces `expected name,amount`. This example expects two plain fields. For quoted text and embedded newlines, use the CSV tool below.

## Local packages, statistics and closures

Run `ku init` in an empty directory. Copy `apps/stats` and `apps/collections` from the [Ku source tree](https://github.com/fengyanweb/ku/tree/v0.0.22/apps) into `vendor/stats` and `vendor/collections` in the project. Keep each package's `ku.mod` and `src`. Run `ku i ./vendor/stats`, `ku i ./vendor/collections` and `ku i --locked` in order. Save the code below as `src/main.ku` and run `ku run --offline src/main.ku`.

<!-- statistics.ku -->

```ku
import { math } from "std"
import { Describe, Percentile } from "@stats/stats"
import { FilterIndices } from "@collections/array"

fn main(): null! {
    values = [9.0, 1.0, 2.0, 4.0]
    summary = Describe(values, false)?
    println(summary.mean)
    println(Percentile(values, 75.0)?)
    println(math.sqrt(6.25))
    threshold = 4.0
    keep = (&v: float): bool => v >= threshold
    println(json.encode(FilterIndices(values, keep))?)
    return ok(null)
}
```

The program prints `4`, `5.25`, `2.5` and `[0,3]`. The call to `Describe(values, false)` computes population variance and standard deviation. Pass `true` for sample statistics, which require at least two values. The percentile argument ranges from 0 to 100. The `FilterIndices` callback captures the threshold and borrows each element through `&v`. The function returns zero-based indices and keeps the original array available.

`std.math` includes `pi`, `sqrt`, `ln`, `pow`, `sin`, `cos`, `floor`, `ceil` and `round`. Numeric arguments must be `float` values. Use `math.is_finite` to check a result. The [statistics source package](https://github.com/fengyanweb/ku/tree/v0.0.22/apps/stats) provides dot products, norms and percentiles.

## Checking, testing and building

Save the following test as `normalization_test.ku`. Run `ku fmt --check normalization_test.ku` to check formatting without writing the file. Run `ku test normalization_test.ku` to execute the test. A failed assertion produces a nonzero exit status.

<!-- normalization_test.ku -->

```ku
fn main() {
    if ("  Ku  ".trim() != "Ku") panic("unexpected whitespace")
}
```

- Keep `ku.mod` and `ku.lock` with the project. Restore locked dependencies in a fresh directory before checking, running or building offline.
- From the sample directory, run `ku check strings.ku` and `ku build strings.ku -o demo`. With the default Apple Command Line Tools on macOS, a repeated build targeting the same output may reuse the native result after validating the inputs and existing executable. Changing the toolchain, options or output may trigger recompilation. If a function edit changes the generated C, the whole C translation unit is recompiled.
- In VS Code, use `Ku: Show Version` to check the CLI selected by the extension. Member suggestions use generic calls and declared callback results. Use `ku check` for type and ownership errors.

## Run the subtitle and streaming CSV tools from source

From the Ku 0.0.22 source root on macOS, use Python 3, Rust and a C toolchain. Prepare the local dependencies listed in the [CSV tool instructions](https://github.com/fengyanweb/ku/tree/v0.0.22/apps/csv-report/stream).

```sh
(cd apps/subtool && ku i --locked && ku build --release --locked -o subtool)
apps/subtool/subtool stats "apps/subtool/samples/采访 中文.srt"
python3 -IB apps/csv-report/stream/build.py "$(command -v ku)" "$PWD/apps/csv-report/stream/.ku/tools/csv-stream"
apps/csv-report/stream/.ku/tools/csv-stream apps/csv-report/samples/销售.csv --value 收入 --group 城市 --sort mean --desc --format json
```

The subtitle sample has 3 cues covering 4200 milliseconds. In the grouped report, Beijing has a mean of 8.5 and Shanghai has a median of 10.5. The missing value for Xi’an is excluded from the mean. The tool reads UTF-8 CSV in blocks and handles quotes across block boundaries and embedded newlines. Exact percentiles and sorting use temporary files. Default limits are 256 KiB per input record, 4096 groups and 512 MiB of temporary data in total. Keep the adjacent `ku-runtime.d` directory when moving the executable.

In a separate temporary directory, create a subdirectory named `样本` containing a test `.txt` file. Build the [file organizer](https://github.com/fengyanweb/ku/tree/v0.0.22/apps/file-organizer) from source and use its absolute path with arguments `rename 样本 --type txt --prefix 已校对-`. By default, this previews the changes. Check the destinations and conflicts before applying them.

## Send text to a local child process

This example runs on macOS and Linux. Install the Rust and C toolchains and cache the Cargo dependencies listed in the bridge lockfile. Run `ku init` in an empty directory. Copy the entire `apps/devtools/process` directory from the Ku source tree to `./process` and run `ku i ./process`. Save this as `src/main.ku`.

<!-- process.ku -->

```ku
import { RunInput } from "@localprocess/api"

fn main(): null! {
    answer = RunInput("/bin/cat", ["-"], "来自 Ku 的输入\n", 2000)?
    if (answer.status != 0) fail answer.stderr
    print(answer.stdout)
    return ok(null)
}
```

Run `ku run src/main.ku`. The output is `来自 Ku 的输入`. `RunInput` passes arguments directly to the executable and sends UTF-8 text to standard input. The last argument is the timeout in milliseconds. Check `status` for a nonzero exit. Launch failures and timeouts propagate through `?`. This call blocks the current thread. Use it only in trusted local command-line tools.

## Asynchronous database example

The [`apps/tasks-api`](https://github.com/fengyanweb/ku/tree/v0.0.22/apps/tasks-api) project combines asynchronous HTTP and PostgreSQL. Create requests use `request_id` for deduplication. Updates require the current `version`. Queries use bound parameters. Follow the project README to run with a temporary private database. The service listens on loopback only.
