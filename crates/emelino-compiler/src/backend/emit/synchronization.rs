//! Typed entry points for the Queue and Semaphore waits in the fixed scheduler.
use super::features::{Context, SuspendContext};
use super::suspend::prepare_result;
use super::*;

pub(super) fn emit_runtime(
    layouts: &TypeLayouts<'_>,
    writer: &mut Writer,
) -> Result<(), Vec<Error>> {
    for (name, kind) in [
        ("SEMAPHORE", layouts.semaphore_kind()),
        ("QUEUE", layouts.queue_kind()),
        ("QUEUE_ITEM", layouts.queue_item_kind()),
    ] {
        writer.line(&format!("#define EMELA_{name}_KIND UINT32_C({kind})"));
    }
    writer.line(include_str!("runtime/synchronization.c"));
    for &ty in &layouts.runtime.queue_offer_types {
        let represented = layouts.type_repr(ty) != Repr::Void;
        let parameter = if represented {
            format!(", {} emela_v_0", layouts.c_type(ty))
        } else {
            String::new()
        };
        writer.begin_block(&format!(
            "static inline EMELA_UNUSED void emela_offer_{}(emela_fiber *fiber, emela_queue *queue, int32_t *result{parameter})",
            ty.index()
        ));
        writer
            .begin_block("if (queue->closed || (fiber == NULL && queue->size == queue->capacity))");
        writer.line("if (result != NULL) *result = 0;");
        writer.line("return;");
        writer.end_block();
        writer.line("EmelaAny emela_v_1 = {0};");
        if represented {
            let f = deferred::coerce_function(layouts, ty, TypeId::ANY);
            let vars: Vec<_> = f.vars.iter().map(|(id, _)| id).collect();
            emit_coerce(layouts, &f, Some(vars[1]), vars[0], writer)?;
        }
        writer.line("emela_queue_offer(fiber, queue, result, emela_v_1);");
        writer.end_block();
    }
    for &option in &layouts.runtime.queue_option_types {
        let ty = option_payload_type(layouts, option).expect("validated Queue element");
        let f = deferred::coerce_function(layouts, TypeId::ANY, ty);
        let vars: Vec<_> = f.vars.iter().map(|(id, _)| id).collect();
        let represented = layouts.type_repr(ty) != Repr::Void;
        let none = option_variant_expression(layouts, &f, option, "None", None)?;
        let some = option_variant_expression(
            layouts,
            &f,
            option,
            "Some",
            represented.then_some("emela_v_1"),
        )?;
        writer.begin_block(&format!(
            "static inline EMELA_UNUSED void emela_queue_deliver_{}(void *out, int found, EmelaAny emela_v_0)",
            option.index()
        ));
        writer.line(&format!("{} *result = out;", layouts.c_type(option)));
        writer.line(&format!("if (!found) {{ *result = {none}; return; }}"));
        if represented {
            writer.line(&format!("{} emela_v_1 = {{0}};", layouts.c_type(ty)));
            emit_coerce(layouts, &f, Some(vars[1]), vars[0], writer)?;
        } else {
            writer.line("(void)emela_v_0;");
        }
        writer.line(&format!("*result = {some};"));
        writer.end_block();
    }
    Ok(())
}

pub(super) fn emit(
    context: &mut Context<'_, '_>,
    dst: Option<VarId>,
    value: &Value,
) -> Result<(), Vec<Error>> {
    let Value::Fiber { op, args, .. } = value else {
        unreachable!()
    };
    if matches!(op, FiberOp::Offer | FiberOp::Take | FiberOp::Acquire) {
        let arg = |i| {
            operand_expression(&args[i]).map_err(|why| unsupported(&context.function.name, why))
        };
        let a = arg(0)?;
        if *op == FiberOp::Acquire {
            return control::emit_immediate_wait(
                context,
                &format!("!emela_semaphore_claim({a}, {}, 1)", arg(1)?),
            );
        }
        let blocked = if *op == FiberOp::Offer {
            "q->size == q->capacity"
        } else {
            "q->size == 0"
        };
        context.writer.begin_block("");
        context.writer.line(&format!("emela_queue *q = {a};"));
        control::emit_immediate_wait(context, &format!("!q->closed && {blocked}"))?;
        context.writer.end_block();
    }
    operation(
        context.layouts,
        context.function,
        context.writer,
        dst,
        *op,
        args,
        None,
    )
}

pub(super) fn emit_suspend(
    context: &mut SuspendContext<'_, '_>,
    statement: &Stmt,
) -> Result<(), Vec<Error>> {
    let Stmt::Let {
        dst,
        value: Value::Fiber { op, args, .. },
        ..
    } = statement
    else {
        unreachable!()
    };
    context.writer.line("fiber->sync_served = 0;");
    context
        .writer
        .line("if (emela_should_unwind(fiber)) return;");
    prepare_result(context.layouts, context.function, *dst, context.writer);
    context
        .writer
        .line(&format!("frame->base.pc = {};", context.next));
    operation(
        context.layouts,
        context.function,
        context.writer,
        *dst,
        *op,
        args,
        Some("fiber"),
    )?;
    context.writer.line("return;");
    Ok(())
}

/// A Permits release is a suspend closure even when the enclosing function
/// has an Immediate effect row. Drive only that closure, never other ready tasks.
pub(super) fn emit_immediate_release(writer: &mut Writer, callee: VarId) {
    let name = variable_name(callee);
    writer.begin_block("");
    writer.line("EmelaFiber release = emela_fiber_create();");
    writer.line("emela_fiber *cleanup = emela_fiber_get(release);");
    writer.line(&format!(
        "if ({name}.call == NULL) emela_scheduler_invalid();"
    ));
    writer.line(&format!("{name}.call(cleanup, {name}.env);"));
    writer.line("emela_resume_drive(cleanup);");
    writer.line("if (!emela_fiber_done(release)) emela_sync_blocked();");
    writer.line("emela_fiber_release(release);");
    writer.end_block();
}

fn operation(
    layouts: &TypeLayouts<'_>,
    function: &Function,
    writer: &mut Writer,
    dst: Option<VarId>,
    op: FiberOp,
    args: &[Operand],
    fiber: Option<&str>,
) -> Result<(), Vec<Error>> {
    let arg = |i| operand_expression(&args[i]).map_err(|why| unsupported(&function.name, why));
    let a = arg(0)?;
    let target = dst
        .map(|v| format!("&{}", variable_name(v)))
        .unwrap_or_else(|| "NULL".into());
    let expression = match op {
        FiberOp::Semaphore => format!("emela_semaphore_new({a})"),
        FiberOp::Queue => format!("emela_queue_new({a})"),
        FiberOp::Available => format!("((emela_semaphore *){a})->available"),
        FiberOp::Size => format!("((emela_queue *){a})->size"),
        FiberOp::Acquire => format!(
            "emela_semaphore_acquire({}, {a}, {})",
            fiber.unwrap_or("NULL"),
            arg(1)?
        ),
        FiberOp::TryAcquire => format!("emela_semaphore_try_acquire({a}, {})", arg(1)?),
        FiberOp::Release => format!("emela_semaphore_release({a}, {})", arg(1)?),
        FiberOp::Close => format!("emela_queue_close({a})"),
        FiberOp::Offer | FiberOp::TryOffer => {
            let ty = operand_type(function, &args[1])
                .ok_or_else(|| invalid_flow_ir(&function.name, "missing Queue element"))?;
            let value = if layouts.type_repr(ty) == Repr::Void {
                String::new()
            } else {
                format!(", {}", arg(1)?)
            };
            let caller = if op == FiberOp::Offer {
                fiber.unwrap_or("NULL")
            } else {
                "NULL"
            };
            writer.line(&format!(
                "emela_offer_{}({caller}, {a}, {target}{value});",
                ty.index()
            ));
            return Ok(());
        }
        FiberOp::Take | FiberOp::QueuePoll => {
            let delivery = dst
                .map(|v| format!("emela_queue_deliver_{}", function.vars[v].ty.index()))
                .unwrap_or_else(|| "NULL".into());
            let caller = if op == FiberOp::Take {
                fiber.unwrap_or("NULL")
            } else {
                "NULL"
            };
            writer.line(&format!(
                "emela_queue_take({caller}, {a}, {target}, {delivery});"
            ));
            return Ok(());
        }
        _ => unreachable!("synchronization selector"),
    };
    if let Some(dst) = dst {
        if matches!(op, FiberOp::Semaphore | FiberOp::Queue) {
            writer.assign(
                &variable_name(dst),
                &format!("(EmelaAny){{.payload.any_box = {expression}}}"),
            );
        } else {
            writer.assign(&variable_name(dst), &expression);
        }
    } else if matches!(op, FiberOp::Semaphore | FiberOp::Queue) {
        writer.line(&format!("emela_heap_release({expression});"));
    } else {
        writer.line(&format!("(void){expression};"));
    }
    Ok(())
}
