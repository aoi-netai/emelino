//! Bytewise ASCII conversion. Copy first so overlapping input and output views are safe.
use super::super::*;

pub(super) fn emit(
    context: &mut BuiltinContext<'_, '_>,
    dst: Option<VarId>,
    op: Builtin,
    args: &[Operand],
) -> Emission {
    let (dst, inputs) = builtin_utilities::prepare(
        context,
        dst,
        op,
        args,
        1,
        ResultType::Exact(Type::String),
        |layouts, function, args| operand_is_string(layouts, function, &args[0]),
    )?;
    let lower = op == Builtin::StringAsciiLower;
    let out = variable_name(dst);
    let name = &context.function.name;
    if let Operand::Const(Const::String(value)) = &args[0] {
        let converted = if lower {
            value.to_ascii_lowercase()
        } else {
            value.to_ascii_uppercase()
        };
        let literal = constant_expression(&Const::String(converted))
            .map_err(|variant| unsupported(name, variant))?
            .expect("String constant has an expression");
        context.writer.assign(&out, &literal);
        return Ok(());
    }
    let Some((buffer, capacity)) = context.string_buffers.buffer(dst) else {
        return Err(invalid_flow_ir(
            name,
            "ASCII conversion needs an output buffer",
        ));
    };
    context.writer.assign(
        &out,
        &format!(
            "emela_emb_string_copy_to_output({}, {buffer}, {capacity}, {capacity})",
            inputs[0]
        ),
    );
    context
        .writer
        .begin_block(&format!("for (uint32_t i = 0; i < {out}.length; ++i)"));
    // Use the ASCII byte values directly, independent of the target's locale.
    let (from, to) = if lower { (0x41, 0x5a) } else { (0x61, 0x7a) };
    context
        .writer
        .line(&format!("unsigned char c = (unsigned char){buffer}[i];"));
    context.writer.line(&format!(
        "if (c >= {from} && c <= {to}) {buffer}[i] = (char)(c ^ 0x20);"
    ));
    context.writer.end_block();
    Ok(())
}
