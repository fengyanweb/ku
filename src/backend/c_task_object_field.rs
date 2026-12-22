//! Lower required scalar projections only at actual use sites. The host read
//! reserves the independent scalar payload (or lookup error) before allocation.
//! No pointer into a source table survives the operation or a Task suspension.
use super::*;
use crate::ir::task_lower::sums::{mask, BOOL, INT, NIL, STR};

impl FrameEmitter<'_> {
    pub(super) fn emit_object_default(
        &self,
        out: &mut COutput,
        dst: SlotId,
        source: SlotId,
        key: SlotId,
        default: SlotId,
    ) -> KuResult<()> {
        let value = self.place(source);
        let key = self.place(key);
        let dest = self.place(dst);
        let default_expr = if self.slot_type(default)? == &IrType::Str {
            format!("ku_v_str(ku_string_move(&{}))", self.place(default))
        } else {
            super::super::ku_value_wrap(self.slot_type(default)?, &self.place(default))?
        };
        // Only absence selects the default. A present null is still a hit.
        // A failed reservation must never be mistaken for a missing key.
        out.push_str(&format!(
            "  if ({value}.tag==KU_OBJECT && !ku_object_get({value}.as.o,{key})) {{\n    {dest}={default_expr};\n  }} else {{\n    KuResult_kuvalue field=ku_task_host_json_get((KuTaskAdapterHostV1*)clock->host,{value},{key});\n    if (!field.ok) {{\n      if(cleanup)ku_error_drop(&field.error);\n"
        ));
        self.emit_runtime_error(out, "ku_error_move(&field.error)")?;
        out.push_str(&format!("    }}\n    {dest}=field.value;\n  }}\n"));
        self.set_init(out, dst, true);
        Ok(())
    }

    pub(super) fn emit_required_object_field(
        &self,
        out: &mut COutput,
        dst: SlotId,
        source: SlotId,
        key: SlotId,
    ) -> KuResult<()> {
        let dest = self.place(dst);
        let key = self.place(key);
        let ty = self.slot_type(dst)?;
        let tags = match ty {
            IrType::Int => INT,
            IrType::Bool => BOOL,
            IrType::Str => STR,
            IrType::Null => NIL,
            _ => mask(ty).ok_or_else(|| unsupported("non-scalar Task projection"))?,
        };
        let aggregate = mask(ty).is_some();
        out.push_str(&format!(
            "  {{ KuResult_kuvalue field=ku_task_host_json_get((KuTaskAdapterHostV1*)clock->host,{},{});\n",
            self.place(source), key
        ));
        // The Get helper has already charged and allocated the missing-key
        // message. The ordinary index diagnostic fits in that same buffer.
        // Never mutate a static message or an unrelated budget/OOM error.
        out.push_str(&format!(
            r#"  if(!field.ok) {{
    static const uint8_t prefix[]="object has no key '";
    KuString *message=&field.error.message;
    if(message->storage==KU_STRING_OWNED && message->ptr &&
       message->capacity>=sizeof(prefix) && message->capacity-sizeof(prefix)>={key}.len &&
       ku_string_equal(field.error.code,ku_string_static((const uint8_t*)"missing_key",11))) {{
      memcpy(message->ptr,prefix,sizeof(prefix)-1u);
      if({key}.len)memcpy(message->ptr+sizeof(prefix)-1u,{key}.ptr,{key}.len);
      message->len=sizeof(prefix)+{key}.len;
      message->ptr[message->len-1u]='\'';
    }}
    if(cleanup)ku_error_drop(&field.error);
"#
        ));
        self.emit_runtime_error(out, "ku_error_move(&field.error)")?;
        out.push_str("  }\n");
        if aggregate {
            out.push_str(&format!("  {dest}={};\n", c_zero_initializer(ty)?));
        }
        out.push_str("  switch(field.value.tag) {\n");
        for (bit, tag, member, value) in [
            (INT, "KU_INT", "integer", "field.value.as.i"),
            (BOOL, "KU_BOOL", "boolean", "field.value.as.b"),
            (STR, "KU_STR", "text", "ku_string_move(&field.value.as.s)"),
            (NIL, "KU_NULL", "", "0"),
        ] {
            if tags & bit == 0 {
                continue;
            }
            out.push_str(&format!("  case {tag}: "));
            if aggregate {
                out.push_str(&format!("{dest}.tag={bit}; "));
                if bit != NIL {
                    out.push_str(&format!("{dest}.{member}={value}; "));
                }
            } else {
                out.push_str(&format!("{dest}={value}; "));
            }
            out.push_str("break;\n");
        }
        out.push_str("  default: ku_value_drop(&field.value);\n");
        self.emit_runtime_error(
            out,
            &format!(
                "ku_error_make({},{},{})",
                c_static_utf8_string("object"),
                c_static_utf8_string("type_mismatch"),
                c_static_utf8_string("object field does not match its checked type")
            ),
        )?;
        out.push_str("  }\n  ku_value_drop(&field.value);\n");
        self.set_init(out, dst, true);
        out.push_str("  }\n");
        Ok(())
    }
}
