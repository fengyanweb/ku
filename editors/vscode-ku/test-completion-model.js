const assert = require("assert");
const fs = require("fs");
const model = require("./out/completionModel");

assert.deepStrictEqual(model.memberCompletionLabels("http", "s"), ["status", "statusText", "service", "server"]);
assert.deepStrictEqual(model.memberCompletionLabels("http", "se"), ["service", "server"]);
assert.deepStrictEqual(model.memberCompletionLabels("http", "ser"), ["service", "server"]);
assert.deepStrictEqual(model.memberCompletionLabels("http", "serve"), ["server"]);
assert(!model.memberCompletionLabels("http", "s").some((label) => label.startsWith("std.")));
assert(!model.memberCompletionLabels("http", "s").some((label) => label.startsWith("http.")));
assert.deepStrictEqual(model.memberCompletionLabels("task", ""), ["stats", "stress"]);
assert.deepStrictEqual(model.memberCompletionLabels("task", "a"), []);
assert.deepStrictEqual(model.memberCompletionLabels("task", "st"), ["stats", "stress"]);
for (const label of ["status", "cancel", "await_timeout"]) {
  assert(!model.memberCompletionLabels("task", "").includes(label));
}
assert.deepStrictEqual(model.memberCompletionLabels("req", ""), ["method", "path", "params", "query", "headers", "body"]);
assert.deepStrictEqual(model.memberCompletionLabels("req", "p"), ["path", "params"]);
assert.deepStrictEqual(model.memberCompletionLabels("res", ""), []);
assert(model.memberCompletionLabels("http", "").includes("html"));
assert.deepStrictEqual(model.memberCompletionLabels("status", "not"), ["notModified", "notFound", "notAcceptable", "notImplemented"]);
assert.deepStrictEqual(model.memberCompletionLabels("code", "SUCCESS"), ["SUCCESS"]);
assert.deepStrictEqual(model.memberCompletionLabels("router", "g"), ["get"]);
assert.deepStrictEqual(model.memberCompletionLabels("app", "listen"), ["listen"]);
assert.deepStrictEqual(model.memberCompletionLabels("values", ""), ["len", "try_get", "push", "concat", "map", "first", "last", "is_empty"]);
assert.deepStrictEqual(model.memberCompletionLabels("time", "d"), ["date", "datetime", "duration", "diff", "days_in_month"]);
assert.deepStrictEqual(model.memberCompletionLabels("json", "e"), ["encode"]);
assert.deepStrictEqual(model.memberCompletionLabels("json", "d"), ["decode"]);
for (const name of ["encode", "decode", "parse", "try_parse", "stringify"]) {
  assert(model.memberCompletionLabels("json", "").includes(name));
  assert(model.globalCompletionLabels().includes(`json.${name}`));
}
assert.deepStrictEqual(model.memberCompletionLabels("object", ""), ["get_or"]);
assert.deepStrictEqual(model.memberCompletionLabels("string", "ch"), ["chars"]);
assert.deepStrictEqual(model.memberCompletionLabels("text", "ch"), ["chars"]);
assert.deepStrictEqual(model.memberCompletionLabels("string", "by"), ["byte_len"]);
assert.deepStrictEqual(model.memberCompletionLabels("text", "by"), ["byte_len"]);
assert.deepStrictEqual(model.stdRootModules, ["fs", "http", "string", "array", "object", "json", "config", "time", "task", "pg", "redis", "mysql", "bytes", "net", "lexer", "parser", "zstd", "gzip", "deflate", "cli", "math"]);
assert.deepStrictEqual(model.memberCompletionLabels("pg"), ["client"]);
assert.deepStrictEqual(model.memberCompletionLabels("redis"), ["client"]);
assert.deepStrictEqual(model.memberCompletionLabels("mysql"), ["client"]);
assert.ok(!model.stdFunctions.includes("pg.connect"));
assert.ok(!model.stdFunctions.includes("pg.pool"));
assert.ok(!model.stdFunctions.includes("pg.query_params"));
assert.ok(!model.stdFunctions.includes("redis.connect"));
assert.ok(!model.stdFunctions.includes("redis.auth"));
assert.ok(!model.stdFunctions.includes("redis.get_required"));
assert.ok(!model.stdFunctions.includes("mysql.connect"));
assert.ok(!model.stdFunctions.includes("mysql.query_params"));
assert(!model.keywords.includes("println"));
assert(model.builtins.includes("println"));
assert.strictEqual(model.globalCompletionLabels().filter((label) => label === "println").length, 1);

assert.deepStrictEqual(model.stdImportPathLabels("std.h"), ["std.http"]);
assert.deepStrictEqual(model.stdImportPathLabels("std."), [
  "std.fs",
  "std.http",
  "std.string",
  "std.array",
  "std.object",
  "std.json",
  "std.config",
  "std.time",
  "std.task",
  "std.pg",
  "std.redis",
  "std.mysql",
  "std.bytes",
  "std.net",
  "std.lexer",
  "std.parser",
  "std.zstd",
  "std.gzip",
  "std.deflate",
  "std.cli",
  "std.math",
]);

assert(!model.globalCompletionLabels().includes("http.service"));
assert(!model.globalCompletionLabels().includes("http.server"));
assert(model.globalCompletionLabels().includes("http.statusText"));
assert(model.globalCompletionLabels().includes("object.get_or"));
assert(model.globalCompletionLabels().includes("string.chars"));
assert(model.globalCompletionLabels().includes("string.byte_len"));
assert(model.globalCompletionLabels().includes("config.yaml"));
assert(model.globalCompletionLabels().includes("std.http"));
assert(model.globalCompletionLabels().includes("task.stress"));
assert(model.globalCompletionLabels().includes("async"));
assert(model.globalCompletionLabels().includes("await"));

const snippets = fs.readFileSync("snippets/ku.json", "utf8");
const httpSnippet = JSON.parse(snippets)["http server app"].body.join("\n");
for (const forbidden of ["req, res", "(req, res)", "res.write", "res.end", "reply.send", "writer"]) {
  assert(!httpSnippet.includes(forbidden), `http snippet must not include ${forbidden}`);
}
assert(httpSnippet.includes("http.service()"));
assert(httpSnippet.includes("fn health()"));
assert(httpSnippet.includes("app.get(\"/json\", fn(req)"));

console.log("ku completion model ok");

// The development SDK exposes program arguments only through an actual import.
const { analyzeSource, expressionBefore } = require("./out/semanticModel");
const argv = 'import { cli } from "std"\nfn main(): null! {\n args = cli.args()?\n println(args.len())\n return ok(null)\n}';
const argvModel = analyzeSource(argv);
assert.deepStrictEqual(argvModel.memberSymbols("cli", argv.indexOf("println")).map(s => s.name), ["args", "env"]);
assert.strictEqual(argvModel.resolveExpression("args.join(\",\")", argv.lastIndexOf("args")).name, "str");
assert.strictEqual(argvModel.resolveExpression('cli.env("LANG")?', argv.lastIndexOf("args")).name, "str");
const dev = analyzeSource('import "std.fs"');
assert.strictEqual(dev.resolveExpression('fs.size("demo")?', 0).name, "int");
assert.strictEqual(dev.resolveExpression('fs.modified_unix("demo")?', 0).name, "int");
assert.strictEqual(dev.resolveExpression('"中🙂".index_of("🙂")', 0).name, "int");
assert.strictEqual(dev.resolveExpression('"12".parse_int()?', 0).name, "int");
assert.strictEqual(dev.resolveExpression('"3.14".parse_float()?', 0).name, "float");
assert.strictEqual(dev.resolveExpression('string.parse_float("3.14")?', 0).name, "float");
assert.strictEqual(dev.resolveExpression("math.sqrt(9.0)", 0).kind, "unknown");
const math = analyzeSource('import { math } from "std"');
assert.strictEqual(math.resolveExpression("math.is_nan(math.pi())", 0).name, "bool");
assert.strictEqual(math.resolveExpression("math.pow", 0).parameters.length, 2);
assert.strictEqual(math.resolveExpression("math.sqrt", 0).parameters[0].type.name, "float");
assert.strictEqual(math.resolveExpression("math.pi", 0).parameters.length, 0);
assert.strictEqual(math.memberSymbols("math", 0).length, 24);
assert.strictEqual(dev.resolveExpression('string.split("a,b", ",")', 0).name, "[str]");
assert.strictEqual(dev.resolveExpression('"a".lines().join(",")', 0).name, "str");
assert(!dev.memberSymbols("[1]", 0).some(m => m.name === "join"));
assert.strictEqual(argvModel.resolve("args", argv.lastIndexOf("args")).type.name, "[str]");
assert.strictEqual(argvModel.resolveExpression("args[0]", argv.lastIndexOf("args")).name, "str");
assert.deepStrictEqual(analyzeSource("").memberSymbols("cli", 0), []);
const binding = 'fn a(data: int) {\n v = {data: data}\n println(v.data) // data\n println("data")\n}\nfn b(data: int) { println(data) }';
const names = analyzeSource(binding);
const local = names.localReferences(binding.indexOf("data"), "newData");
assert.deepStrictEqual(local.uses.map(token => token.start), [binding.indexOf("data}")]);
assert.strictEqual(names.localReferences(binding.indexOf("data"), "v"), undefined);
assert.strictEqual(names.localReferences(binding.indexOf(".data") + 1), undefined);
assert.strictEqual(names.localReferences(binding.indexOf("data: data")), undefined);
const template = 'fn a(n: int) { println(`{n}`) }';
assert.strictEqual(analyzeSource(template).localReferences(template.indexOf("n:"), "k"), undefined);

// Match cli.rs::ImportKind::Glob. An uppercase declaration is imported
// directly, the basename is not a namespace, and promoted names can change.
let library = "struct Reply { title: str }\nfn Make(p: str): Reply { return Reply { title: p } }";
const localImports = {
  resolveImport(path, name) {
    if (path !== "models" && path !== "time" && path !== "./copy") return undefined;
    const exports = analyzeSource(library).visibleSymbols(library.length).filter(s => /^[A-Z]/.test(s.name));
    if (name) return exports.find(s => s.name === name)?.type;
    return { kind: "object", members: new Map(exports.map(s => [s.name, s])) };
  }
};
const consumer = 'import "models"\nfn main() {\n value = Make("中文🙂")\n println(value.title)\n}';
const glob = analyzeSource(consumer, localImports);
const cursor = consumer.indexOf("println");
assert.deepStrictEqual(glob.visibleSymbols(cursor).map(s => s.name).sort(), ["Make", "Reply", "main", "value"]);
assert.deepStrictEqual(glob.memberSymbols("value", cursor).map(s => s.name), ["title"]);
assert.strictEqual(glob.resolve("Make", cursor).type.parameters[0].name, "p");
assert.strictEqual(glob.localReferences(consumer.indexOf("value"), "Make"), undefined);
assert.strictEqual(glob.resolve("models", cursor), undefined);
assert.strictEqual(glob.resolveExpression('Make("x").title', cursor).name, "str");
assert.strictEqual(glob.typeFromAnnotation("Reply", cursor).kind, "object");
assert.strictEqual(analyzeSource('import "models"\nimport "./copy"', localImports).resolve("Make", 0), undefined);
const ns = analyzeSource('import time from "time"', localImports);
assert.strictEqual(ns.resolveExpression("time.now()", 0).kind, "unknown");
assert.strictEqual(ns.resolveExpression("time.Make()", 0).name, "Reply");
assert.strictEqual(analyzeSource('import { Make as New } from "models"', localImports)
  .resolveExpression("New()", 0).name, "Reply");
library = library.replace(/title/g, "caption");
assert.deepStrictEqual(glob.memberSymbols("value", cursor).map(s => s.name), ["caption"]);
assert.strictEqual(analyzeSource("").resolveExpression("time.now()", 0).name, "int");
assert.strictEqual(analyzeSource("").resolveExpression("fs.read()", 0).kind, "unknown");
console.log("ku glob, alias, namespace, implicit module and saved export contracts ok");

// Generic calls reuse declared type variables. Never specialize unrelated
// functions named "map" or "push" based on the spelling of the call.
const generic = `fn Identity<Item>(x: Item): Item { return x }
fn Pick<T, U>(n: T, value: U): U { return value }
fn Same<T>(a: T, b: T): T { return a }
fn Show(value: int): str { return str(value) }
async fn Fetch<T>(value: T): T! { return ok(value) }
fn map(value: int): int { return value }
fn main() {
    text = Identity("Ku")
    xs = [1, 2]
    ys = xs.map(fn(n: int): str { return str(n) })
    zs = array.push(ys, text)
    println(zs.join("|"))
}`;
const calls = analyzeSource(generic);
const where = generic.indexOf("println");
const resultOf = source => calls.resolveExpression(source, where);
assert.equal(resultOf("text").name, "str");
assert.equal(resultOf("ys").name, "[str]");
assert.equal(resultOf("zs").name, "[str]");
assert.equal(resultOf("xs.map").signature.label, "Array.map(mapper: fn(int): U): [U]");
assert.equal(resultOf("xs.map(Show)").elementType.name, "str");
assert.equal(resultOf('xs.map(fn(n: int): str { return str(n) }).join(",")').name, "str");
assert.equal(resultOf("array.first(ys)").nullable, true);
assert.equal(resultOf("array.try_get(ys, 0)?").name, "str");
assert.equal(resultOf("Pick(1, [xs])").name, "[[int]]");
assert.equal(resultOf("(await Fetch(text))?").name, "str");
// Signature help, hover, and member completion all look up the postfix
// expression. An outer await applies after the call and must not hide it.
const awaitedCall = 'return (await /* order */ Fetch(text))?';
const awaitedName = expressionBefore(awaitedCall, awaitedCall.indexOf("(text)"));
assert.equal(awaitedName.text, "Fetch");
assert.equal(awaitedName.start, awaitedCall.indexOf("Fetch"));
assert.equal(resultOf(awaitedName.text).kind, "function");
assert.equal(expressionBefore("await client.fetch").text, "client.fetch");
assert.equal(expressionBefore("await task").text, "task");
assert.equal(expressionBefore("await registry[key]").text, "registry[key]");
assert.equal(expressionBefore("await client().fetch").text, "client().fetch");
assert.equal(expressionBefore("await"), undefined);
assert.equal(resultOf(expressionBefore("return (await Fetch(text))?").text).name, "str");
assert.equal(resultOf("map(2)").name, "int");
assert.equal(resultOf("Same(1, 42)").name, "int");
assert.equal(resultOf('Same(1, "x")').kind, "unknown");
assert.equal(resultOf("Identity()").kind, "unknown");
assert.equal(resultOf("Identity(missing)").kind, "unknown");
assert.equal(calls.resolve("n", where), undefined);
assert(calls.memberSymbols("zs", where).some(s => s.name === "join"));
assert(!calls.memberSymbols("xs.map(missing)", where).some(s => s.name === "join"));
library = "fn Echo<T>(value: T): T { return value }";
assert.equal(analyzeSource('import { Echo } from "models"', localImports)
  .resolveExpression('Echo("w")', 0).name, "str");
const query = "fn Query(req: HttpRequest, key: str): str { return req.query[key].trim() }";
const queryModel = analyzeSource(query);
assert(queryModel.memberSymbols("req.query[key]", query.indexOf("trim")).some(s => s.name === "trim"));
assert.equal(queryModel.resolveExpression("req[key]", query.indexOf("trim")).kind, "unknown");
console.log("ku generic calls, callbacks, asynchronous results and SDK string maps ok");
const wide = "fn Same<T>(a: T, b: T): T { return a }\nfn main() {\nv0 = 1\n" +
  Array.from({length: 16}, (_, i) => `v${i+1} = Same(v${i}, v${i})\n`).join("") + "println(v16)\n}";
const wideModel = analyzeSource(wide);
wideModel.resolve("v16", wide.indexOf("println"));
assert.equal(wideModel.resolveExpression("Same(1, 2)", wide.indexOf("println")).name, "int");
