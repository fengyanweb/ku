use super::*;

impl FunctionLowerer<'_> {
    /// Project the two value tables already supported by direct std.http
    /// reads. Never materialize module functions or an untyped module object.
    /// Both tables are present, so their default expressions are not evaluated.
    pub(super) fn lower_module_projection(
        &mut self,
        bindings: &[ObjectDestructureBinding],
    ) -> KuResult<()> {
        for binding in bindings {
            if let Some(name) = &binding.local {
                let (intrinsic, ty) = match binding.field.as_str() {
                    "code" => ("__ku_http_code_object", HTTP_CODE_OBJECT_TYPE),
                    "status" => ("__ku_http_status_object", HTTP_STATUS_OBJECT_TYPE),
                    _ => return Err(KuError::runtime("not a constant table", binding.span)),
                };
                let table = self.emit_temp(intrinsic_expr(
                    intrinsic,
                    vec![],
                    IrType::Named(ty.to_string()),
                ))?;
                self.store_or_define_name(
                    name,
                    table,
                    binding.span,
                    self.binding_is_boxed(name, binding.span),
                )?;
            }
        }
        Ok(())
    }
}
