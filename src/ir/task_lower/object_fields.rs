//! A required projection is not a Result and must not silently add a '?'.
//! Shape evidence belongs to a particular materialized constructor. A runtime
//! string key can select any field and needs a tagged value if types differ.
use super::*;

impl FunctionLowerer<'_> {
    pub(super) fn object_projection_type(
        &mut self,
        source: SlotId,
        key: &Expr,
        span: Span,
    ) -> KuResult<IrType> {
        let (state, index) = self.object_origins[&source];
        let TaskOp::JsonObject { fields, .. } = &self.function.states[state.0].operations[index]
        else {
            return Err(unsupported("unverified Task object origin", span));
        };
        let literal = match &key.kind {
            ExprKind::Literal(Literal::String(text)) => Some(text),
            _ => None,
        };
        self.budget.analysis(fields.len(), span)?;
        let mut single = None;
        let mut mixed = false;
        for (name, field) in fields {
            if literal.is_some_and(|key| key != name) {
                continue;
            }
            let TaskSlotType::Value {
                ty: ty @ (IrType::Int | IrType::Bool | IrType::Str | IrType::Null),
                borrowed: false,
            } = &self.function.slots[field.0].ty
            else {
                return Err(unsupported("non-scalar Task object projection", span));
            };
            mixed |= single.is_some_and(|previous| ty != previous);
            single = Some(ty);
        }
        if let Some(ty) = single.filter(|_| !mixed) {
            return Ok(ty.clone());
        }
        // Includes a statically missing key: preserve its runtime hard error,
        // including side effects of evaluating the object and key.
        Ok(sums::payload(&[
            TypeName::Int,
            TypeName::Bool,
            TypeName::String,
            TypeName::Null,
        ])
        .expect("primitive Task sum"))
    }
}
