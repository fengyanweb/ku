//! Synchronous checked projections through a mutable object tree. Intermediates
//! never escape this helper or become frame owners. No new fields in KuObject.
use super::*;

pub(super) fn emit(out: &mut COutput, program: &IrProgram) -> KuResult<()> {
    let read = program_uses_intrinsic(program, "__ku_object_path_read");
    let write = program_uses_intrinsic(program, "__ku_object_path_write");
    let validate = program_uses_intrinsic(program, "__ku_object_path_validate");
    if !(read || write || validate) {
        return Ok(());
    }
    out.push_str(
        r#"static KuObject* __ku_object_walk(KuObject* root, const KuString* keys, size_t count) {
  for (size_t i = 0; i < count; i++) {
    const KuValue* child = ku_object_get(root, keys[i]);
    if (!child || child->tag != KU_OBJECT || !child->as.o) {
      static const uint8_t message[] = "missing object field or invalid field receiver";
      __ku_sync_raise_http_json(message, sizeof(message) - 1u);
      return NULL;
    }
    root = child->as.o;
  }
  return root;
}

"#,
    );
    if read {
        out.push_str(r#"static KuValue __ku_object_path_read(KuObject* root, const KuString* keys, size_t count) {
  KuObject* parent = __ku_object_walk(root, keys, count - 1);
  return parent ? __ku_object_required_field(parent, keys[count-1]) : ku_v_null();
}

"#);
    }
    if validate {
        out.push_str(r#"static int __ku_object_path_validate(KuObject* root, const KuString* keys, size_t count) {
  // Resolving the receiver checks that its place exists. The index
  // expression must still run before checking if that value accepts keys.
  KuObject* parent = __ku_object_walk(root, keys, count - 1);
  if (parent && !ku_object_get(parent, keys[count-1])) {
    static const uint8_t message[] = "object has no key";
    __ku_sync_raise_http_json(message, sizeof(message) - 1u);
  }
  return 0;
}

"#);
    }
    if write {
        out.push_str(r#"static int __ku_object_path_write(KuObject* root, const KuString* keys, size_t count, KuValue value) {
  KuObject* parent = __ku_object_walk(root, keys, count - 1);
  if (!parent) {
    ku_value_drop(&value);
  } else if (!ku_object_try_set_copy_key(parent, keys[count-1], &value)) {
    ku_value_drop(&value);
    static const uint8_t message[] = "object allocation failed";
    __ku_sync_raise_http_json(message, sizeof(message) - 1u);
  }
  return 0;
}

"#);
    }
    out.check()
}

pub(super) fn call(name: &str, args: &[IrExpr], ty: &IrType) -> KuResult<String> {
    let Some((root, tail)) = args.split_first() else {
        return Err(unsupported("missing object path root"));
    };
    if !matches!(&root.ty, IrType::Named(n) if n=="__ku_object") {
        return Err(unsupported("object path requires an object receiver"));
    }
    let (keys, value) = match name {
        "__ku_object_path_read" if ir_type_is_ku_value(ty) => (tail, String::new()),
        "__ku_object_path_validate" if *ty == IrType::Null => (tail, String::new()),
        "__ku_object_path_write" if *ty == IrType::Null => {
            let Some((value, keys)) = tail.split_last() else {
                return Err(unsupported("missing object path value"));
            };
            if !ir_type_is_ku_value(&value.ty)
                || crate::ir::ir_expr_is_borrowed(root)
                || crate::ir::ir_expr_is_borrowed(value)
            {
                return Err(unsupported("invalid object path store"));
            }
            (keys, format!(", {}", c_value_expr(value)?))
        }
        _ => return Err(unsupported("invalid object path operation")),
    };
    if keys.is_empty() || !keys.iter().all(|key| key.ty == IrType::Str) {
        return Err(unsupported("object path requires string keys"));
    }
    let literals = keys
        .iter()
        .map(c_expr)
        .collect::<KuResult<Vec<_>>>()?
        .join(", ");
    Ok(format!(
        "{name}({}, (const KuString[]){{{literals}}}, {}u{value})",
        c_expr(root)?,
        keys.len()
    ))
}
