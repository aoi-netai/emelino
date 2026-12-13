//! Select only known total scalar callbacks for direct Int array construction.
//! A pointer guard retains the original function body for unknown callbacks.
use super::*;

pub(super) fn prepare(
    module: &CompiledModule,
    layouts: &TypeLayouts<'_>,
    adapters: &[FunctionRefAdapter],
) -> HashMap<FnId, Vec<FnId>> {
    // Ordinary call emission also checks cancellation in this runtime mode.
    // Keep that path until the builder has explicit unwind cleanup support.
    if (layouts.runtime.has_cause_raise && layouts.runtime.has_unwind) || layouts.has_cell_cycles()
    {
        return HashMap::new();
    }
    let program = &module.lowered;
    let mut result = HashMap::new();
    for &map in &module.int_array_maps {
        if !module.emitted_functions.contains(&map) {
            continue;
        }
        let callback_type = program.functions[map].vars[program.functions[map].params[1]].ty;
        let callbacks = program
            .functions
            .iter()
            .filter_map(|(id, function)| {
                if !module.emitted_functions.contains(&id) || !total(program, function) {
                    return None;
                }
                let compatible = if let Some(&environment) = module.closures.functions.get(&id) {
                    let environment = &module.closures.environments[environment];
                    environment.function_type == callback_type
                        && environment
                            .captures
                            .iter()
                            .all(|c| scalar(program.core.ty(c.ty)))
                } else {
                    adapters
                        .iter()
                        .any(|a| a.target == id && a.function_type == callback_type)
                };
                compatible.then_some(id)
            })
            .collect::<Vec<_>>();
        if !callbacks.is_empty() {
            result.insert(map, callbacks);
        }
    }
    result
}

fn scalar(ty: &Type) -> bool {
    matches!(ty, Type::Int | Type::Int64 | Type::Float | Type::Bool)
}

fn total(program: &Program, function: &Function) -> bool {
    if function.fails
        || function.suspends
        || function.constant
        || function.external.is_some()
        || function.derivation.is_some()
        || function.ret != TypeId::INT
    {
        return false;
    }
    let [parameter, rest @ ..] = function.params.as_slice() else {
        return false;
    };
    // The scalar proof below also excludes any use of the optional evidence table.
    if function.vars[*parameter].ty != TypeId::INT
        || !(rest.is_empty() || matches!(rest, [ev] if function.vars[*ev].ty == TypeId::EVIDENCE))
    {
        return false;
    }
    fn operand(program: &Program, function: &Function, value: &Operand) -> bool {
        match value {
            Operand::Var(v) => scalar(program.core.ty(function.vars[*v].ty)),
            Operand::Const(c) => matches!(
                c,
                Const::Int(_) | Const::Int64(_) | Const::Float(_) | Const::Bool(_)
            ),
        }
    }
    fn sequence(
        program: &Program,
        function: &Function,
        id: SeqId,
        seen: &mut HashSet<SeqId>,
    ) -> bool {
        if !seen.insert(id) {
            return true;
        }
        let seq = &function.seqs[id];
        for &statement in &seq.stmts {
            let valid = match &function.stmts[statement] {
                Stmt::Let {
                    dst: None,
                    value: Value::Const(Const::Unit),
                    on_defect: None,
                    on_suspend: None,
                } => true,
                Stmt::Let {
                    dst: Some(dst),
                    value,
                    on_defect: None,
                    on_suspend: None,
                } if scalar(program.core.ty(function.vars[*dst].ty)) => match value {
                    Value::Const(c) => operand(program, function, &Operand::Const(c.clone())),
                    Value::Coerce(source) => function.vars[*source].ty == function.vars[*dst].ty,
                    Value::Prim { op, ty, args } => {
                        *ty != PrimTy::String
                            && !matches!(op, PrimOp::Div | PrimOp::Rem)
                            && args.iter().all(|v| operand(program, function, v))
                    }
                    _ => false,
                },
                Stmt::If {
                    dst,
                    cond,
                    then,
                    else_,
                } => {
                    dst.is_none_or(|v| scalar(program.core.ty(function.vars[v].ty)))
                        && operand(program, function, cond)
                        && sequence(program, function, *then, seen)
                        && sequence(program, function, *else_, seen)
                }
                _ => false,
            };
            if !valid {
                return false;
            }
        }
        match &seq.term {
            Term::Return(Some(value)) | Term::Yield(Some(value)) => {
                operand(program, function, value)
            }
            Term::Return(None) | Term::Yield(None) => true,
            _ => false,
        }
    }
    function
        .body
        .is_some_and(|body| sequence(program, function, body, &mut HashSet::new()))
}
