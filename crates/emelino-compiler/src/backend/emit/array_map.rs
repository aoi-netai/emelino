//! Direct construction for structurally proved Int map + known total callback.
use super::*;

pub(super) fn emit(plan: &PlannedModule<'_>, id: FnId, function: &Function, writer: &mut Writer) {
    let Some(callbacks) = plan.int_array_maps.get(&id) else {
        return;
    };
    let callback_type = function.vars[function.params[1]].ty;
    let evidence = if matches!(&plan.layouts.shapes.types[callback_type], Type::Fn(ft) if ft.ev) {
        ", NULL"
    } else {
        ""
    };
    let input = variable_name(function.params[0]);
    let callback = variable_name(function.params[1]);
    let conditions = callbacks
        .iter()
        .map(|target| {
            let closure = plan.input.closures.functions.contains_key(target);
            let name = if closure {
                plan.names[target].clone()
            } else {
                function_ref_adapter_name(*target, callback_type)
            };
            format!(
                "({callback}.call == {name} && {callback}.env {} NULL)",
                if closure { "!=" } else { "==" }
            )
        })
        .collect::<Vec<_>>();
    writer.begin_block(&format!("if ({})", conditions.join(" || ")));
    writer
        .line("/* A proved total scalar callback can build its output without temporary Lists. */");
    let array = plan.layouts.array_name(function.ret);
    writer.line(&format!("const {array} *emela_map_input = {input};"));
    writer
        .line("uint32_t emela_map_length = emela_map_input == NULL ? 0 : emela_map_input->length;");
    writer.line(&format!("emela_heap_retain({input});"));
    if plan.layouts.is_managed_value(callback_type) {
        writer.line(&format!("emela_heap_retain({callback}.env);"));
    }
    writer.line(&format!(
        "{array} *emela_map_result = {array}_new(emela_map_length);"
    ));
    writer.begin_block(
        "for (uint32_t emela_map_i = 0; emela_map_i < emela_map_length; ++emela_map_i)",
    );
    writer.line(&format!("emela_map_result->values[emela_map_i] = {callback}.call({callback}.env, emela_map_input->values[emela_map_i]{evidence});"));
    writer.end_block();
    if plan.layouts.is_managed_value(callback_type) {
        writer.line(&format!("emela_heap_release({callback}.env);"));
    }
    writer.line(&format!("emela_heap_release({input});"));
    writer.line("return emela_map_result;");
    writer.end_block();
}
