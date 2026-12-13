//! crate::contract::ir::FiberOp::DeferredAwait
use super::super::*;
pub(in crate::backend::emit) fn emit(
    context: &mut Context<'_, '_>,
    dst: &Option<VarId>,
    value: &Value,
) -> Result<(), Vec<Error>> {
    let Value::Fiber { args, .. } = value else {
        unreachable!()
    };
    let [handle] = args.as_slice() else {
        return Err(invalid_flow_ir(
            &context.function.name,
            "Deferred.await arity",
        ));
    };
    let ty = deferred::value_type(context.layouts, context.function, handle)?;
    let cell =
        operand_expression(handle).map_err(|why| unsupported(&context.function.name, why))?;
    context.writer.begin_block("");
    context.writer.line(&format!(
        "emela_deferred_slot *slot = emela_deferred_get_await({cell});"
    ));
    control::emit_immediate_wait(context, "!slot->full")?;
    if let Some(dst) = dst
        && context.layouts.type_repr(ty) != Repr::Void
    {
        context.writer.assign(
            &variable_name(*dst),
            &format!("emela_deferred_read_{}(slot->value)", ty.index()),
        );
    }
    context.writer.end_block();
    Ok(())
}

pub(in crate::backend::emit) fn emit_suspend(
    context: &mut SuspendContext<'_, '_>,
    statement: &Stmt,
) -> Result<(), Vec<Error>> {
    let layouts = context.layouts;
    let function = context.function;
    let writer = &mut *context.writer;
    let next = &context.next;
    if let Stmt::Let {
        dst,
        value:
            Value::Fiber {
                op: crate::contract::ir::FiberOp::DeferredAwait,
                args,
                on_fail: None,
            },
        ..
    } = statement
    {
        prepare_result(layouts, function, *dst, writer);
        writer.line(&format!("frame->base.pc = {next};"));
        deferred::emit_await(layouts, function, *dst, args, writer)?;
        writer.line("return;");
    } else {
        unreachable!("suspend operation entry")
    };
    Ok(())
}
