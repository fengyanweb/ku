"""Bundle the checked JSON reader from the existing C backend, only at install time."""
from hashlib import sha256
from pathlib import Path
import re


DIGEST = "9c56121777c5a36e6aa0a1c652e9ef38846b82c6f556d23bb9e723895742c3e3"


def reader_header(source):
    def piece(start, stop):
        left = source.index(start)
        return source[left:source.index(stop, left)]

    # Keep the selected ABI private to translation units with an owned local
    # JSON result. In particular the existing object and string helpers can
    # coexist with this decoder. Use counted input and output even for NULs.
    definitions = [
        "#include <stdint.h>\n#include <stdbool.h>\n#include <stddef.h>\n#include <stdio.h>\n"
        "#include <stdlib.h>\n#include <string.h>\n#include <errno.h>\n#include <math.h>",
        piece("typedef enum { KU_NULL=0,", "static void ku_value_drop(KuValue*);"),
        "#if defined(_MSC_VER)\n"
        + piece("typedef volatile __int64 KuAtomicRefcount;", "static void ku_atomic_refcount_init")
        + "#else\n" + piece("typedef _Atomic size_t KuAtomicRefcount;", "static void ku_atomic_refcount_init")
        + "#endif",
        piece("typedef struct KuEnvHeader {", "} KuEnvHeader;") + "} KuEnvHeader;",
        piece("#define KU_JSON_MAX_INPUT_BYTES", "} KuJsonParser;") + "} KuJsonParser;",
        piece("#define ku_object_malloc(site, bytes)", "#endif"),
        "typedef struct { bool ok; KuValue value; KuError error; } KuResult_kuvalue;",
        "typedef struct { bool ok; int64_t value; KuError error; } KuResult_int;",
        "typedef struct { bool ok; KuString value; KuError error; } KuResult_str;",
    ]
    text = "\n".join((
        piece("static KuValue ku_v_null(void) {", "static KuValue ku_v_function("),
        piece("static KuError ku_object_out_of_memory_error(void) {", "static KuObject* ku_object_clone(KuObject* object) {"),
        piece("static KuResult_kuvalue ku_object_out_of_memory_result(void) {", "static KuResult_kuvalue ku_value_index_result("),
        piece("static KuError ku_json_error(const char*", "static inline int ku_json_entry_order("),
    ))
    for line in source.splitlines():
        if re.match(r"^\s*static \w+ ku_(string_(static|drop|equal|move)|error_(make|drop))\(", line):
            text += "\n" + line.strip().rstrip("\\").replace("\\n", "\n")
    functions = {}
    for match in re.finditer(r"^static [^;(\n]+?\b(ku_\w+)\([^;{]*\)\s*\{", text, re.M):
        left = match.start()
        first = text[left:text.index("\n", left)]
        end = left + len(first) if first.endswith("}") else text.index("\n}", left) + 2
        functions[match[1]] = text[left:end]

    # Follow C references, retaining the exact checked allocation, depth,
    # duplicate-key, UTF-8, number and failure-unwind behavior of Stage 0.
    needed = {"ku_json_parse", "ku_value_get_result", "ku_value_as_int", "ku_value_as_str"}
    done = {"ku_object_malloc", "ku_object_calloc", "ku_object_realloc"}
    while needed - done:
        name = min(needed - done)
        needed.update(re.findall(r"\b(ku_\w+)\s*\(", functions[name]))
        done.add(name)
    selected = [body for name, body in functions.items() if name in needed]
    definitions.extend(body.split("{", 1)[0].strip() + ";" for body in selected)
    definitions.extend(selected)
    # obj[key]? borrows the document and yields one owned projected value.
    # as_str/as_int consume it, including all error paths. Transfer the error
    # payload once to the same checked-call protocol as any dependency.
    for kind, zero in (("str", "(KuString){0}"), ("int", "0")):
        definitions.append(f"""static inline KuResult_{kind} ku_project_{kind}(KuValue owner, KuString key) {{
  KuResult_kuvalue field = ku_value_get_result(owner, key);
  if (!field.ok) return (KuResult_{kind}){{ false, {zero}, field.error }};
  return ku_value_as_{kind}(field.value);
}}""")

    code = private_symbols("\n\n".join(definitions))
    return ("#ifndef KU_LINKED_JSON_H\n#define KU_LINKED_JSON_H\n" + code + "\n#endif\n").encode()


def private_symbols(code):
    def rename(match):
        name = match[0]
        if name == "KuString":
            return "KuProjectionString"
        if name == "KuError":
            return "KuBootstrapError"
        if name.startswith("KU_STRING_"):
            return "KU_PROJECTION_" + name[3:]
        if name.startswith("Ku"):
            return "KuLJ" + name[2:]
        if name.startswith("KU_"):
            return "KU_LJ_" + name[3:]
        return "ku_lj_" + name[3:]

    return re.sub(r"\b(Ku\w+|KU_[A-Z_0-9]+|ku_\w+)\b", rename, code)


def index_extension(source):
    # Preserve the Stage 0 integer-index checks and owned-result protocol.
    # Retain all of its helpers from the already fingerprinted reader.
    first = source.index("static KuResult_kuvalue ku_value_index_result(KuValue value, int64_t index) {")
    end = source.index("\n}", first) + 2
    body = source[first:end].replace("static ", "static inline ", 1)
    functions = [body]
    for kind, zero in (("str", "(KuString){0}"), ("int", "0")):
        functions.append(f"""static inline KuResult_{kind} ku_project_index_{kind}(KuValue owner, int64_t index) {{
  KuResult_kuvalue item = ku_value_index_result(owner, index);
  if (!item.ok) return (KuResult_{kind}){{ false, {zero}, item.error }};
  return ku_value_as_{kind}(item.value);
}}""")
    return (private_symbols("\n\n".join(functions)) + "\n").encode()


def entry_conversions():
    """Keep the existing ABI for caught or propagated errors and field projections."""
    lines = ["#if defined(KU_LJ_ENTRY)"]
    for expected in ("int", "str"):
        lines.extend([
            f"static inline KuLJResult_{expected} ku_lj_uncaught_as_{expected}(KuLJValue value) {{",
            # Conversion consumes the input, including its failure path.
            "  KuLJValueTag tag = value.tag;",
            f"  KuLJResult_{expected} result = ku_lj_value_as_{expected}(value);",
            "  if (result.ok) return result;",
            "  switch (tag) {",
        ])
        for actual in ("null", "bool", "float", "str", "int", "object", "array"):
            if expected == actual:
                continue
            message = f"expected {expected} value, got {actual}"
            lines.extend([
                f"    case KU_LJ_{actual.upper()}:",
                "      ku_lj_string_drop(&result.error.message);",
                f'      result.error.message = ku_lj_string_static((const uint8_t*)"{message}", {len(message)});',
                "      break;",
            ])
        lines.extend(["    default: break;", "  }", "  return result;", "}"])
    lines.extend(["#else", "#define ku_lj_uncaught_as_str ku_lj_value_as_str",
                  "#define ku_lj_uncaught_as_int ku_lj_value_as_int", "#endif", ""])
    return "\n".join(lines).encode()


INDEX_DIGEST = "9dee6bd6fea2ec116da48f4988c339aff1bc79eb2d6fc610c5f6eb5e09e60b4b"
INDEX_START = b"static inline KuLJResult_kuvalue ku_lj_value_index_result("


# Preserve the entire reviewed index04 reader verbatim, including its guard.
# The optional writer uses the same checked buffer and UTF-8 routines. A
# separate guard also permits a later include after a reader-only include.
READER_SHA256 = "172e5984fe0a2b2f9ef4ad7ab3197b2662a8582d70990df89a331b637eabb7a4"
FINITE_SHA256 = "38ed11b996f3ae4c01722c9853fde8781b823ce225d81e0c32ed8fa8a25a614c"
WRITER_START = b"#ifdef KU_LJ_WRITE\n#ifndef KU_LINKED_JSON_WRITE_H\n#define KU_LINKED_JSON_WRITE_H\n"
WRITER_SHA256 = "8543149f0c6226b126438e631807d2b2b3975d38a1c2ff2976ad8297f7de4e4b"


def writer_extension(source):
    # Same locked dtoa fragment as copy_numeric.py, without the display
    # extension. Private symbols let the normal scalar output coexist.
    first = source.index("#define KU_DTOA_BIG_BASE ")
    finite = source[first:source.index("static KuError ku_json_error(", first)]
    if sha256(finite.encode()).hexdigest() != FINITE_SHA256:
        raise ValueError("review the changed Ku numeric runtime")
    first = source.index("static inline int ku_json_entry_order(")
    stringify = source.index("static KuResult_str ku_json_stringify(KuValue value) {", first)
    writer = source[first:source.index("\n}", stringify) + 2]
    # The Stage 0 serializer borrows the payload, including when encoding
    # fails. This adapter holds no reference after the call. A boxed JSON
    # null is a valid value and differs from an invalid storage address.
    adapter = """static inline KuResult_str ku_json_encode(const KuValue* owner) {
  if (!owner) return (KuResult_str){ false, (KuString){0},
      ku_json_error("stringify_error", "json.stringify does not support value") };
  return ku_json_stringify(*owner);
}
"""
    return WRITER_START + private_symbols(finite + writer + "\n\n" + adapter).encode() + b"#endif\n#endif\n"


def split_bundle(data):
    reader, marker, body = data.partition(WRITER_START)
    if sha256(reader).hexdigest() != READER_SHA256:
        raise ValueError("review the changed indexed Ku JSON reader")
    if not marker or sha256(marker + body).hexdigest() != WRITER_SHA256:
        raise ValueError("review the changed Ku JSON writer")
    return reader, marker + body


def copy_linked_json(backend, runtime):
    backend = Path(backend)
    source = backend / "c.rs"
    suffix = entry_conversions() + b"#endif\n"
    if source.is_file():
        content = source.read_text(encoding="utf-8")
        base = reader_header(content)
        extension = index_extension(content)
        writer = writer_extension(content)
    else:
        # Reinstall from a self-contained bundle without requiring Stage 0.
        data, writer = split_bundle((backend / "linked_json.h").read_bytes())
        at = data.find(INDEX_START)
        if at < 0 or not data.endswith(suffix):
            raise ValueError("expected a Ku JSON reader with checked integer indexing")
        base = data[:at] + b"#endif\n"
        extension = data[at:-len(suffix)]
    if sha256(base).hexdigest() != DIGEST or not base.endswith(b"#endif\n"):
        raise ValueError("review the changed Ku JSON reader")
    if sha256(extension).hexdigest() != INDEX_DIGEST or not extension.startswith(INDEX_START):
        raise ValueError("review the changed Ku JSON array index implementation")
    reader = base[:-len(b"#endif\n")] + extension + suffix
    bundle = reader + writer
    if source.is_file():
        split_bundle(bundle)
    (Path(runtime) / "linked_json.h").write_bytes(bundle)
