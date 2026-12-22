//! On-demand synchronous display functions. Existing print primitives and
//! owned/borrowed lowering are unchanged. Only unit enums have a closed display
//! table; never silently drop the contents of a payload variant.
use super::{
    c_expr, c_ident, c_static_utf8_string, enum_type_name, expr_children, program_uses_object,
    unsupported, walk_inst_exprs, walk_terminator_exprs, COutput, IrCallKind, IrExpr, IrExprKind,
    IrInst, IrProgram, IrType, KuResult,
};
use std::collections::HashSet;

// Reuse the exact decimal conversion already present in the C runtime's raw
// string, without enabling a DOM or altering that runtime. Locate at rustc
// compile time using a bounded skip table, then copy just the needed bytes
// (a slice into include_bytes! could embed the complete compiler source).
const fn locate(input: &[u8], start: usize, marker: &[u8]) -> usize {
    let len = marker.len();
    assert!(len != 0);
    let mut skip = [len; 256];
    let mut k = 0;
    while k + 1 < len {
        skip[marker[k] as usize] = len - 1 - k;
        k += 1;
    }
    let mut i = start;
    while i + len <= input.len() {
        let mut n = 0;
        while n < len && input[i + n] == marker[n] {
            n += 1;
        }
        if n == len {
            return i;
        }
        i += skip[input[i + len - 1] as usize];
    }
    panic!("missing finite float helper boundary in the native runtime")
}

const DTOA: &str = {
    const SOURCE: &[u8] = include_bytes!("c.rs");
    const BEGIN: usize = locate(SOURCE, 0, b"#define KU_DTOA_BIG_BASE ");
    const END: usize = locate(SOURCE, BEGIN, b"static KuError ku_json_error(");
    const BYTES: [u8; END - BEGIN] = {
        let mut bytes = [0; END - BEGIN];
        bytes.copy_from_slice(SOURCE.split_at(BEGIN).1.split_at(END - BEGIN).0);
        bytes
    };
    match std::str::from_utf8(&BYTES) {
        Ok(text) => text,
        Err(_) => panic!("invalid finite float helper"),
    }
};

// The finite conversion writes at most KU_DTOA_TEXT_CAP bytes. The existing
// concat copies the local bytes into an independent, charged string, including
// when invoked under synchronous Task allocation hooks.
const FLOAT_BYTES: &str = r#"
static size_t __ku_display_digits(double value, char buffer[KU_DTOA_TEXT_CAP]) {
  if (isnan(value)) { memcpy(buffer, "NaN", 3); return 3; }
  if (isinf(value)) {
    if (value < 0) { memcpy(buffer, "-inf", 4); return 4; }
    memcpy(buffer, "inf", 3); return 3;
  }
  size_t length = 0;
  if (!ku_dtoa_format_finite(value, buffer, KU_DTOA_TEXT_CAP, &length)) {
    fprintf(stderr, "finite float formatting failed\n");
    exit(1);
  }
  return length;
}
"#;

const FLOAT_STR: &str = r#"
static KuString __ku_display_float(double value) {
  char buffer[KU_DTOA_TEXT_CAP];
  size_t length = __ku_display_digits(value, buffer);
  return ku_string_concat((KuString){0}, ku_string_static((const uint8_t*)buffer, length));
}
"#;

// Runner's Display is *not* JSON. Reuse only the byte buffer, UTF-8 key
// comparison and decimal conversion. Preserve spaces, unquoted strings,
// embedded NUL, functions and the object even after a failed conversion.
const VALUE_STR: &str = r#"
static bool __ku_display_add(KuJsonBuffer* out, const void* bytes, size_t len) {
  return ku_json_buffer_append(out, (const uint8_t*)bytes, len, SIZE_MAX, NULL, "display too large");
}

static bool __ku_display_write(KuJsonBuffer* out, KuValue value, size_t depth);

static bool __ku_display_fields(KuJsonBuffer* out, const KuObject* object, size_t depth) {
  size_t count = object ? object->len : 0;
  if (!__ku_display_add(out, "{ ", 2) || count > SIZE_MAX / sizeof(KuEntry*)) return false;
  if (!count) return __ku_display_add(out, " }", 2);
  KuEntry** entries = (KuEntry**)malloc(count * sizeof(*entries));
  if (!entries) return false;
  size_t used = 0;
  for (size_t i = 0; i < object->cap && used < count; i++) {
    if (object->entries[i].used) entries[used++] = &object->entries[i];
  }
  if (used > 1) qsort(entries, used, sizeof(*entries), ku_json_entry_compare);
  bool ok = used == count;
  for (size_t i = 0; ok && i < count; i++) {
    const KuEntry* entry = entries[i];
    ok = (!i || __ku_display_add(out, ", ", 2))
        && __ku_display_add(out, entry->key.ptr, entry->key.len)
        && __ku_display_add(out, ": ", 2)
        && __ku_display_write(out, entry->value, depth + 1);
  }
  free(entries);
  return ok && __ku_display_add(out, " }", 2);
}

static bool __ku_display_write(KuJsonBuffer* out, KuValue value, size_t depth) {
  if (depth > KU_MAX_CALL_DEPTH) return false;
  switch (value.tag) {
    case KU_NULL: return __ku_display_add(out, "null", 4);
    case KU_BOOL: return value.as.b ? __ku_display_add(out, "true", 4) : __ku_display_add(out, "false", 5);
    case KU_STR: return __ku_display_add(out, value.as.s.ptr, value.as.s.len);
    case KU_INT: {
      char digits[24];
      int len = snprintf(digits, sizeof(digits), "%lld", (long long)value.as.i);
      return len > 0 && (size_t)len < sizeof(digits) && __ku_display_add(out, digits, (size_t)len);
    }
    case KU_FLOAT: {
      char digits[KU_DTOA_TEXT_CAP];
      size_t length = __ku_display_digits(value.as.f, digits);
      return __ku_display_add(out, digits, length);
    }
    case KU_FUNCTION: return __ku_display_add(out, "<function>", 10);
    case KU_OBJECT: return __ku_display_fields(out, value.as.o, depth);
    case KU_ARRAY: {
      if (!__ku_display_add(out, "[", 1)) return false;
      const KuValueArray* array = value.as.arr;
      for (size_t i = 0; array && i < array->len; i++) {
        if ((i && !__ku_display_add(out, ", ", 2))
            || !__ku_display_write(out, array->data[i], depth + 1)) return false;
      }
      return __ku_display_add(out, "]", 1);
    }
    default: return false;
  }
}

static KuString __ku_display_value(KuValue value) {
  KuJsonBuffer out = {0};
  if (__ku_display_write(&out, value, 0)) return ku_json_buffer_take_string(&out);
  ku_json_buffer_drop(&out);
  /* A failed charged allocation already has a status. Let the ordinary
     synchronous call epilogue unwind it rather than exiting the process. */
#ifdef ku_string_clone
  if (__ku_task_sync_allocation.status) return (KuString){0};
#endif
  ku_object_internal_fail("cannot format value (allocation failed or nesting too deep)");
  return (KuString){0};
}
"#;

#[derive(Default)]
struct DisplayUses {
    float: bool,
    print_float: bool,
    print_tagged: bool,
    value: bool,
    enums: HashSet<String>,
}

impl DisplayUses {
    fn display_type(&mut self, mut ty: &IrType, print: bool) {
        while let IrType::Nullable(inner) = ty {
            ty = inner;
        }
        self.print_float |= print && *ty == IrType::Float;
        if let IrType::Named(name) = ty {
            self.print_tagged |= crate::ir::union::tagged_name(name);
            if let Some(name) = enum_type_name(name) {
                self.enums.insert(name.to_string());
            }
        }
    }

    fn expression(&mut self, value: &IrExpr) {
        if let IrExprKind::Call {
            kind: IrCallKind::Intrinsic(name),
            args,
            ..
        } = &value.kind
        {
            if let [arg] = args.as_slice() {
                if name == "str" || name == "println" {
                    self.float |= name == "str" && arg.ty == IrType::Float;
                    self.value |= name == "str"
                        && matches!(&arg.ty, IrType::Named(name) if crate::ir::union::tagged_name(name));
                    self.display_type(&arg.ty, name == "println");
                }
            }
        }
        for child in expr_children(value) {
            self.expression(child);
        }
    }
}

fn usage(program: &IrProgram) -> DisplayUses {
    let mut uses = DisplayUses::default();
    for function in &program.functions {
        for block in &function.blocks {
            for inst in &block.instructions {
                if let IrInst::Print(value) = inst {
                    uses.display_type(&value.ty, true);
                }
                walk_inst_exprs(inst, &mut |expr| uses.expression(expr));
            }
            walk_terminator_exprs(&block.terminator, &mut |expr| uses.expression(expr));
        }
    }

    uses
}

pub(super) fn needs_record_buffer(program: &IrProgram) -> bool {
    program
        .layouts
        .enums
        .iter()
        .any(|e| e.name.starts_with("@ku_sum_"))
        && usage(program)
            .enums
            .iter()
            .any(|n| n.starts_with("@ku_sum_"))
}

// Display borrows the active field. Never convert a record to a DOM or
// interpret inactive storage. Emit one helper per reachable record, even
// when two fields (or two sums) use the same nested layout.
fn record_writers(out: &mut COutput, program: &IrProgram, uses: &DisplayUses) -> KuResult<()> {
    let mut records = Vec::new();
    let mut seen = HashSet::new();
    let mut pending: Vec<_> = program
        .layouts
        .enums
        .iter()
        .filter(|e| e.name.starts_with("@ku_sum_") && uses.enums.contains(&e.name))
        .flat_map(|e| &e.variants)
        .flat_map(|v| &v.fields)
        .map(|f| &f.ty)
        .collect();
    let mut arrays = Vec::new();
    while let Some(ty) = pending.pop() {
        if let IrType::Array(inner) = ty {
            if !arrays.contains(&ty) {
                arrays.push(ty);
                pending.push(inner);
                out.push_str(&format!(
                    "static bool __ku_display_{}(KuJsonBuffer*, const {}*);\n",
                    super::c_type_suffix(ty)?,
                    super::c_type(ty)?
                ));
            }
        }
        if let IrType::Named(name) = ty {
            if let Some(layout) = program.layouts.structs.iter().find(|l| &l.name == name) {
                if seen.insert(name) {
                    records.push(layout);
                    pending.extend(layout.fields.iter().map(|f| &f.ty));
                    out.push_str(&format!(
                        "static bool __ku_display_record_{}(KuJsonBuffer*, const {}*);\n",
                        c_ident(name),
                        super::c_struct_type(name)
                    ));
                }
            }
        }
    }
    for ty in arrays {
        let IrType::Array(inner) = ty else {
            unreachable!()
        };
        let test = write_field(program, inner, "p->data[i]")?;
        out.push_str(&format!(
            r#"static bool __ku_display_{}(KuJsonBuffer* out, const {}* p) {{
  if (!__ku_display_add(out, "[", 1)) return false;
  for (size_t i = 0; i < p->len; ++i) {{
    if ((i && !__ku_display_add(out, ", ", 2)) || !{test}) return false;
  }}
  return __ku_display_add(out, "]", 1);
}}
"#,
            super::c_type_suffix(ty)?,
            super::c_type(ty)?
        ));
        out.check()?;
    }
    for layout in records {
        let name = &layout.name;
        out.push_str(&format!(
            "static bool __ku_display_record_{}(KuJsonBuffer* out, const {}* p) {{\n  return {}",
            c_ident(name),
            super::c_struct_type(name),
            literal(&format!("{name} {{ "))
        ));
        let mut fields = layout.fields.iter().collect::<Vec<_>>();
        fields.sort_by_key(|f| &f.name);
        for (i, field) in fields.into_iter().enumerate() {
            let prefix = if i == 0 { "" } else { ", " };
            let key = literal(&format!("{prefix}{}: ", field.name));
            let val = write_field(program, &field.ty, &format!("p->{}", c_ident(&field.name)))?;
            out.push_str(&format!("\n    && {key} && {val}"));
            out.check()?;
        }
        out.push_str(" && __ku_display_add(out, \" }\", 2);\n}\n");
    }
    out.check()
}

fn literal(text: &str) -> String {
    format!(
        "__ku_display_write(out, ku_v_str({}), 0)",
        c_static_utf8_string(text)
    )
}

fn write_field(program: &IrProgram, ty: &IrType, expr: &str) -> KuResult<String> {
    if let IrType::Array(_) = ty {
        return Ok(format!(
            "__ku_display_{}(out, &{expr})",
            super::c_type_suffix(ty)?
        ));
    }
    if let IrType::Named(n) = ty {
        if program.layouts.structs.iter().any(|l| &l.name == n) {
            return Ok(format!("__ku_display_record_{}(out, &{expr})", c_ident(n)));
        }
    }
    if crate::ir::union::is_scalar(ty) || super::ir_type_is_ku_value(ty) {
        return Ok(format!(
            "__ku_display_write(out, {}, 0)",
            super::ku_value_wrap(ty, expr)?
        ));
    }
    Err(unsupported(format!(
        "cannot format union field of type {ty}"
    )))
}

fn display_sum(
    out: &mut COutput,
    program: &IrProgram,
    layout: &super::IrEnumLayout,
) -> KuResult<()> {
    let name = c_ident(&layout.name);
    out.push_str(&format!("static KuString __ku_display_enum_{name}(KuEnum_{name} value) {{\n  KuJsonBuffer storage = {{0}}; KuJsonBuffer* out = &storage;\n  bool ok = false;\n  switch (value.tag) {{\n"));
    for variant in &layout.variants {
        let expr = match variant.fields.first() {
            None => literal("null"),
            Some(f) => write_field(
                program,
                &f.ty,
                &format!("value.payload.V{}.item", variant.tag),
            )?,
        };
        out.push_str(&format!("    case {}: ok = {expr}; break;\n", variant.tag));
    }
    out.push_str(
        r#"  }
  if (ok) return ku_json_buffer_take_string(out);
  ku_json_buffer_drop(out);
#ifdef ku_string_clone
  if (__ku_task_sync_allocation.status) return (KuString){0};
#endif
  ku_object_internal_fail("cannot format union value");
  return (KuString){0};
}
"#,
    );
    out.check()
}

pub(super) fn emit(
    out: &mut COutput,
    program: &IrProgram,
    has_task_json: bool,
    task_real: bool,
) -> KuResult<()> {
    let mut uses = usage(program);
    let records = uses.enums.iter().any(|n| n.starts_with("@ku_sum_"));
    // Do not change the runtime emitted for existing dynamic-object programs.
    // Only programs that construct a tagged union need its float presentation.
    uses.print_tagged &= super::program_uses_intrinsic(program, "__ku_union_inject")
        || super::program_uses_intrinsic(program, "__ku_union_math");
    uses.value |= records;
    if task_real || uses.float || uses.print_float || uses.value || uses.print_tagged {
        if !has_task_json && !program_uses_object(program) {
            out.push_str(DTOA);
        }
        out.push_str(FLOAT_BYTES);
    }
    if uses.print_float {
        out.push_str(
            r#"
static void __ku_print_float(double value) {
  char buffer[KU_DTOA_TEXT_CAP];
  size_t length = __ku_display_digits(value, buffer);
  ku_output_write(buffer, length);
}
"#,
        );
    }
    if task_real {
        out.push_str(
            r#"
static int ku_task_print_float(double value) {
  char buffer[KU_DTOA_TEXT_CAP];
  size_t length = __ku_display_digits(value, buffer);
  return ku_output_write(buffer, length);
}
"#,
        );
    }
    if uses.print_tagged {
        out.push_str(
            r#"
static void __ku_print_tagged(KuValue value) {
  if (value.tag != KU_FLOAT) { ku_value_print(value); return; }
  char text[KU_DTOA_TEXT_CAP];
  size_t n = __ku_display_digits(value.as.f, text);
  ku_output_write(text, n);
}
#define ku_value_print(value) __ku_print_tagged(value)
"#,
        );
    }
    if uses.float {
        out.push_str(FLOAT_STR);
    }
    if uses.value {
        out.push_str(VALUE_STR);
        if records {
            record_writers(out, program, &uses)?;
        }
    }
    for layout in &program.layouts.enums {
        if !uses.enums.remove(&layout.name) {
            continue;
        }
        if layout.name.starts_with("@ku_sum_") {
            display_sum(out, program, layout)?;
            continue;
        }
        let name = c_ident(&layout.name);
        out.push_str(&format!(
            "static KuString __ku_display_enum_{name}(int32_t tag) {{\n  switch (tag) {{\n"
        ));
        for variant in &layout.variants {
            out.check()?;
            if !variant.fields.is_empty() {
                return Err(unsupported(format!(
                    "native C display of enum '{}' with payloads requires an explicit match",
                    layout.name
                )));
            }
            let label = c_static_utf8_string(&format!("{}.{}", layout.name, variant.name));
            out.push_str(&format!("    case {}: return {label};\n", variant.tag));
        }
        out.push_str("    default: fprintf(stderr, \"invalid enum tag\\n\"); exit(1);\n  }\n}\n");
    }
    if !uses.enums.is_empty() {
        return Err(unsupported("display requires a known enum layout"));
    }
    out.check()
}

pub(super) fn enum_text(value: &IrExpr) -> KuResult<String> {
    let IrType::Named(name) = &value.ty else {
        return Err(unsupported("expected enum type"));
    };
    let name = enum_type_name(name).ok_or_else(|| unsupported("expected enum type"))?;
    if crate::ir::union::name(&value.ty).is_some() {
        return Ok(format!(
            "__ku_display_enum_{}({})",
            c_ident(name),
            c_expr(value)?
        ));
    }
    Ok(format!(
        "__ku_display_enum_{}(({}).tag)",
        c_ident(name),
        c_expr(value)?
    ))
}

pub(super) fn print(out: &mut COutput, value: &IrExpr) -> KuResult<()> {
    if crate::ir::union::name(&value.ty).is_some() {
        out.push_str(&format!("  {{ KuString text = {}; ku_string_write(stdout,text); ku_string_drop(&text); }}\n  ku_output_flush();\n",enum_text(value)?));
        return out.check();
    }
    out.push_str(&format!(
        "  ku_string_write(stdout, {});\n  ku_output_flush();\n",
        enum_text(value)?
    ));
    out.check()
}
