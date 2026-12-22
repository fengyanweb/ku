---
title: '标准库'
description: '按用途查找 Ku 官方标准库与示例。'
kuVersion: '0.0.22'
verifiedAt: '2026-12-22'
sources: ['src/stdlib/metadata.rs', 'src/stdlib/mod.rs', 'docs/syntax.md']
sidebar:
  order: 0
---

Ku 标准库随 CLI 一起分发，直接通过 `std` 导入，无需另装包。按任务选择下列模块；每个参考页列出接口、返回值、错误和示例。

## 数据与集合

| 模块                                    | 用途                                             |
| --------------------------------------- | ------------------------------------------------ |
| [string](string/)                       | Unicode 字符串、查找、切片与替换                 |
| [array](array/)                         | 数组读取、组合与映射                             |
| [object](object/)                       | 字符串键对象、字段与默认值                       |
| [json](json/)                           | JSON 编码、解码与动态值转换                      |
| [math 与统计](/zh-cn/docs/local-tools/) | 内置浮点数学函数，以及本地统计包的均值和百分位数 |

## 文件、时间与网络

| 模块              | 用途                             |
| ----------------- | -------------------------------- |
| [fs](fs/)         | UTF-8 文件读写与目录列表         |
| [time](time/)     | 时间戳、日期、格式化、时长与等待 |
| [config](config/) | `.env` 与 YAML 配置              |
| [http](http/)     | HTTP 客户端、路由、请求与响应    |
| [bytes](bytes/)   | 二进制缓冲                       |
| [net](net/)       | TCP 与 TLS 客户端                |

## 数据库与开发工具

| 模块                            | 用途                           |
| ------------------------------- | ------------------------------ |
| [pg / redis / mysql](database/) | 数据库客户端、连接池与结果读取 |
| [lexer / parser](compiler/)     | 词法与语法调试摘要             |

## 导入

```ku
import json from "std.json"
import { http, time } from "std"
```

每页示例都显式导入依赖。各模块的后端支持范围见对应页面和[支持矩阵](/zh-cn/docs/support/)。

返回类型 `T!` 表示 Result，调用后用 `?` 取出成功值并传递错误；也可在 `try` 内使用 `?`，由 `catch` 处理错误。直接返回 `int`、`str` 等普通值的调用不加 `?`。具体写法见[错误处理](/zh-cn/docs/guide/errors/#result-operators)。`&` 参数只读借用，不消费原值，也不隐式复制。返回新字符串或数组所需的分配与输入复制是不同的操作。

[示例集](/zh-cn/docs/examples/)按可直接运行的任务组织；[包与模块](/zh-cn/docs/guide/packages/)介绍你自己的库。`std.task` 是内部观测接口，应用程序通过 `async fn` 与 `await` 使用 Task，见[并发指南](/zh-cn/docs/guide/concurrency/)。
