//! Closure conversion on this compiler's owned contract IR.
//!
//! Adapted from the fixed upstream lower/closure.rs; see docs/migration-source.md.
//! Reachability, lifted bodies, and capture metadata are constructed inside lower.
use super::positions as function_positions;
use crate::contract::lowered::{CaptureBinding, ClosureEnvironment, ClosureMetadata};
use std::collections::{HashMap, HashSet};

use crate::contract::ir::Type;
use crate::contract::ir::{
    Callee, Case, Closure, Const, FnId, Function, LabelId, OnFail, Operand, Program as Module, Seq,
    SeqId, Stmt, StmtId, Suspend, SwitchOn, Term, Value, VarId,
};

use crate::{Error, ErrorKind};

mod local;

#[derive(Default)]
struct BodySlice {
    sequences: HashSet<SeqId>,
    statements: HashSet<StmtId>,
    variables: HashSet<VarId>,
    labels: HashSet<LabelId>,
}

pub(super) fn lower(
    flow: &Module,
    options: &crate::Options,
) -> Result<(Module, ClosureMetadata), Vec<Error>> {
    let mut lowered = flow.clone();
    local::inline_scalar_factories(&mut lowered, options)?;
    let mut result = ClosureMetadata::default();
    let mut next_name = 0usize;
    let mut parent_ordinals: HashMap<FnId, usize> = HashMap::new();
    loop {
        let reachable = runtime_reachable(&lowered, options);
        let next = lowered.functions.iter().find_map(|(id, function)| {
            if !reachable.contains(&id) {
                return None;
            }
            let (positions, _) = function_positions(function);
            function.stmts.iter().find_map(|(statement, stmt)| {
                if !positions.contains_key(&statement) {
                    return None;
                }
                let Stmt::Let {
                    dst: Some(dst),
                    value: Value::Closure(closure),
                    ..
                } = stmt
                else {
                    return None;
                };
                Some((id, statement, *dst, (**closure).clone()))
            })
        });
        let Some((parent, statement, dst, closure)) = next else {
            break;
        };
        let parent_function = lowered.functions[parent].clone();
        let name = loop {
            let name = format!("{}$static_closure_{}", parent_function.name, next_name);
            next_name += 1;
            if lowered
                .functions
                .iter()
                .all(|(_, function)| function.name != name)
            {
                break name;
            }
        };
        let Type::Fn(function_type) = lowered.core.types[parent_function.vars[dst].ty].clone()
        else {
            return Err(invalid_flow_ir(
                &parent_function.name,
                "Closure destination is not a function value",
            ));
        };
        let static_captures = static_capture_constants(&lowered, &parent_function, &closure);
        let (mut lifted, capture_locals) = lift_body(
            &parent_function,
            &closure,
            static_captures.as_deref().unwrap_or_default(),
            &name,
        )?;
        lifted.ret = function_type.ret;
        lifted.fails = function_type.fails;
        lifted.suspends = closure.suspends;
        // Locally invoked scalar closures need no function value or environment.
        // Snapshot captures where the closure is created, then pass them directly.
        if !function_type.fails
            && !function_type.suspends
            && !closure.suspends
            && !super::has_function_recur(&lifted)
            && let Some(calls) = local::direct_calls(&parent_function, dst)
            && closure
                .captures
                .iter()
                .all(|&capture| local::is_scalar(lowered.core.ty(parent_function.vars[capture].ty)))
        {
            local::lift_direct(
                &mut lowered,
                parent,
                statement,
                &closure,
                lifted,
                &capture_locals,
                &calls,
            );
            // Keep the ordinal of later closure families stable across const
            // specializations where a capture may have a managed type.
            *parent_ordinals.entry(parent).or_default() += 1;
            continue;
        }
        let target = lowered.functions.alloc(lifted);
        let ordinal = parent_ordinals.entry(parent).or_default();
        result.families.insert(target, (parent, *ordinal));
        *ordinal += 1;
        if static_captures.is_none() {
            let mut bindings = Vec::with_capacity(closure.captures.len());
            for &source in &closure.captures {
                let local = *capture_locals.get(&source).ok_or_else(|| {
                    invalid_flow_ir(
                        &parent_function.name,
                        "closure capture is absent from the lifted body",
                    )
                })?;
                let ty = parent_function.vars[source].ty;
                bindings.push(CaptureBinding { source, local, ty });
            }
            let environment = result.environments.len();
            result.functions.insert(target, environment);
            result.environments.push(ClosureEnvironment {
                parent,
                function_type: parent_function.vars[dst].ty,
                captures: bindings,
            });
        }
        if let Stmt::Let { value, .. } = &mut lowered.functions[parent].stmts[statement] {
            *value = Value::FnRef(target);
        }
    }

    Ok((lowered, result))
}

fn static_capture_constants(
    module: &Module,
    parent: &Function,
    closure: &Closure,
) -> Option<Vec<(VarId, Const)>> {
    closure
        .captures
        .iter()
        .map(|&capture| {
            if parent.params.contains(&capture)
                || parent.stmts.iter().any(|(_, statement)| matches!(statement, Stmt::Loop { vars, .. } if vars.contains(&capture)))
                || parent.stmts.iter().filter(|(_, statement)| statement.dst() == Some(capture)).count() != 1
            {
                return None;
            }
            let value = parent
                .stmts
                .iter()
                .find_map(|(_, statement)| match statement {
                    Stmt::Let {
                        dst: Some(dst),
                        value: Value::Const(value),
                        ..
                    } if *dst == capture => Some(value.clone()),
                    _ => None,
                })?;
            let ty = parent.vars[capture].ty;
            let valid = match (&module.core.types[ty], &value) {
                (Type::Unit, Const::Unit)
                | (Type::Int, Const::Int(_))
                | (Type::Bool, Const::Bool(_))
                | (Type::Int64, Const::Int64(_))
                | (Type::Float, Const::Float(_))
                | (Type::String, Const::String(_)) => true,
                (Type::Enum(enum_id, _), Const::Int(_)) => {
                    let definition = &module.core.enums[*enum_id];
                    !definition.external
                        && definition
                            .variants
                            .iter()
                            .all(|variant| variant.tys.is_empty())
                }
                _ => false,
            };
            valid.then_some((capture, value))
        })
        .collect()
}

fn lift_body(
    parent: &Function,
    closure: &Closure,
    captures: &[(VarId, Const)],
    name: &str,
) -> Result<(Function, HashMap<VarId, VarId>), Vec<Error>> {
    let mut slice = BodySlice::default();
    visit_sequence(parent, closure.body, &mut slice, name)?;
    for &parameter in &closure.params {
        slice.variables.insert(parameter);
    }
    slice.variables.extend(closure.captures.iter().copied());

    let mut lifted = Function::new(name);
    let mut variable_map = HashMap::new();
    for (variable, data) in parent.vars.iter() {
        if slice.variables.contains(&variable) {
            let mapped = lifted.vars.alloc(data.clone());
            variable_map.insert(variable, mapped);
        }
    }
    lifted.params = closure
        .params
        .iter()
        .map(|parameter| mapped_id(&variable_map, *parameter, name))
        .collect::<Result<Vec<_>, _>>()?;

    let mut label_map = HashMap::new();
    for (label, data) in parent.labels.iter() {
        if slice.labels.contains(&label) {
            let mapped = lifted.labels.alloc(data.clone());
            label_map.insert(label, mapped);
        }
    }

    let mut sequence_map = HashMap::new();
    for (sequence, _) in parent.seqs.iter() {
        if slice.sequences.contains(&sequence) {
            let mapped = lifted.seqs.alloc(Seq {
                stmts: Vec::new(),
                term: Term::Unreachable,
            });
            sequence_map.insert(sequence, mapped);
        }
    }
    let mut statement_map = HashMap::new();
    for (statement, _) in parent.stmts.iter() {
        if slice.statements.contains(&statement) {
            let mapped = lifted.stmts.alloc(Stmt::Let {
                dst: None,
                value: Value::Const(Const::Unit),
                on_defect: None,
                on_suspend: None,
            });
            statement_map.insert(statement, mapped);
        }
    }

    for (old, new) in &label_map {
        lifted.labels[*new] = parent.labels[*old].clone();
    }
    for (old, new) in &statement_map {
        lifted.stmts[*new] = remap_statement(
            parent.stmts[*old].clone(),
            &variable_map,
            &label_map,
            &sequence_map,
            name,
        )?;
    }
    for (old, new) in &sequence_map {
        let sequence = &parent.seqs[*old];
        let statements = sequence
            .stmts
            .iter()
            .map(|statement| mapped_id(&statement_map, *statement, name))
            .collect::<Result<Vec<_>, _>>()?;
        lifted.seqs[*new] = Seq {
            stmts: statements,
            term: remap_term(sequence.term.clone(), &variable_map, &label_map, name)?,
        };
    }
    lifted.body = Some(mapped_id(&sequence_map, closure.body, name)?);
    let body = lifted.body.expect("lifted closure body was assigned");
    let mut initializers = Vec::new();
    for (capture, value) in captures {
        if matches!(value, Const::Unit) {
            continue;
        }
        let Some(&dst) = variable_map.get(capture) else {
            continue;
        };
        initializers.push(lifted.stmts.alloc(Stmt::Let {
            dst: Some(dst),
            value: Value::Const(value.clone()),
            on_defect: None,
            on_suspend: None,
        }));
    }
    initializers.append(&mut lifted.seqs[body].stmts);
    lifted.seqs[body].stmts = initializers;
    Ok((lifted, variable_map))
}

fn visit_sequence(
    function: &Function,
    sequence: SeqId,
    slice: &mut BodySlice,
    _owner: &str,
) -> Result<(), Vec<Error>> {
    if !slice.sequences.insert(sequence) {
        return Ok(());
    }
    let sequence_data = &function.seqs[sequence];
    for &statement_id in &sequence_data.stmts {
        if !slice.statements.insert(statement_id) {
            continue;
        }
        let statement = &function.stmts[statement_id];
        if let Some(dst) = statement.dst() {
            slice.variables.insert(dst);
        }
        match statement {
            Stmt::Let {
                value,
                on_defect,
                on_suspend,
                ..
            } => {
                if let Value::Closure(closure) = value {
                    slice.variables.extend(closure.params.iter().copied());
                    visit_sequence(function, closure.body, slice, _owner)?;
                }
                value.for_each_var(|variable| {
                    slice.variables.insert(variable);
                });
                if let Some(sequence) = on_defect {
                    visit_sequence(function, *sequence, slice, _owner)?;
                }
                if let Some(Suspend { saved, .. }) = on_suspend {
                    slice.variables.extend(saved.iter().copied());
                }
                if let Value::Call {
                    on_fail: Some(edge),
                    ..
                }
                | Value::Fiber {
                    on_fail: Some(edge),
                    ..
                } = value
                {
                    match edge {
                        OnFail::Break(label) => {
                            slice.labels.insert(*label);
                        }
                        OnFail::Handle { error, body } => {
                            slice.variables.insert(*error);
                            visit_sequence(function, *body, slice, _owner)?;
                        }
                        OnFail::Propagate => {}
                    }
                }
            }
            Stmt::If {
                cond, then, else_, ..
            } => {
                add_operand(slice, cond);
                visit_sequence(function, *then, slice, _owner)?;
                visit_sequence(function, *else_, slice, _owner)?;
            }
            Stmt::Switch {
                on, cases, default, ..
            } => {
                slice.variables.insert(match on {
                    SwitchOn::Tag(variable) | SwitchOn::Lit(variable) => *variable,
                });
                for case in cases {
                    visit_sequence(function, case.body, slice, _owner)?;
                }
                if let Some(default) = default {
                    visit_sequence(function, *default, slice, _owner)?;
                }
            }
            Stmt::Loop {
                vars, inits, body, ..
            } => {
                slice.variables.extend(vars.iter().copied());
                for operand in inits {
                    add_operand(slice, operand);
                }
                visit_sequence(function, *body, slice, _owner)?;
            }
            Stmt::Block { label, body, .. } => {
                slice.labels.insert(*label);
                visit_sequence(function, *body, slice, _owner)?;
            }
            Stmt::Protect { body, cleanup, .. } => {
                visit_sequence(function, *body, slice, _owner)?;
                visit_sequence(function, *cleanup, slice, _owner)?;
            }
            Stmt::Dup(variable) | Stmt::Drop(variable) => {
                slice.variables.insert(*variable);
            }
        }
    }
    match &sequence_data.term {
        Term::Yield(value) | Term::Return(value) => {
            if let Some(value) = value {
                add_operand(slice, value);
            }
        }
        Term::Fail(value) | Term::Defect(value) => add_operand(slice, value),
        Term::Break { label, value } => {
            slice.labels.insert(*label);
            if let Some(value) = value {
                add_operand(slice, value);
            }
        }
        Term::Recur(values) => {
            for value in values {
                add_operand(slice, value);
            }
        }
        Term::Unwind | Term::Unreachable => {}
    }
    Ok(())
}

fn add_operand(slice: &mut BodySlice, operand: &Operand) {
    if let Operand::Var(variable) = operand {
        slice.variables.insert(*variable);
    }
}

fn remap_statement(
    statement: Stmt,
    variables: &HashMap<VarId, VarId>,
    labels: &HashMap<LabelId, LabelId>,
    sequences: &HashMap<SeqId, SeqId>,
    owner: &str,
) -> Result<Stmt, Vec<Error>> {
    Ok(match statement {
        Stmt::Let {
            dst,
            mut value,
            on_defect,
            on_suspend,
        } => {
            let mut missing = false;
            if let Value::Closure(closure) = &mut value {
                closure.params = closure
                    .params
                    .iter()
                    .map(|&parameter| mapped_id(variables, parameter, owner))
                    .collect::<Result<Vec<_>, _>>()?;
                closure.body = mapped_id(sequences, closure.body, owner)?;
            }
            value.for_each_var_mut(|variable| {
                if let Some(mapped) = variables.get(variable) {
                    *variable = *mapped;
                } else {
                    missing = true;
                }
            });
            if missing {
                return Err(invalid_flow_ir(
                    owner,
                    "closure body contains an unmapped variable",
                ));
            }
            if let Value::Call {
                on_fail: Some(edge),
                ..
            }
            | Value::Fiber {
                on_fail: Some(edge),
                ..
            } = &mut value
            {
                match edge {
                    OnFail::Break(label) => *label = mapped_id(labels, *label, owner)?,
                    OnFail::Handle { error, body } => {
                        *error = mapped_id(variables, *error, owner)?;
                        *body = mapped_id(sequences, *body, owner)?;
                    }
                    OnFail::Propagate => {}
                }
            }
            Stmt::Let {
                dst: dst
                    .map(|dst| mapped_id(variables, dst, owner))
                    .transpose()?,
                value,
                on_defect: on_defect
                    .map(|sequence| mapped_id(sequences, sequence, owner))
                    .transpose()?,
                on_suspend: on_suspend
                    .map(|suspend| remap_suspend(suspend, variables, owner))
                    .transpose()?,
            }
        }
        Stmt::If {
            dst,
            cond,
            then,
            else_,
        } => Stmt::If {
            dst: dst
                .map(|dst| mapped_id(variables, dst, owner))
                .transpose()?,
            cond: remap_operand(cond, variables, owner)?,
            then: mapped_id(sequences, then, owner)?,
            else_: mapped_id(sequences, else_, owner)?,
        },
        Stmt::Switch {
            dst,
            on,
            cases,
            default,
        } => Stmt::Switch {
            dst: dst
                .map(|dst| mapped_id(variables, dst, owner))
                .transpose()?,
            on: match on {
                SwitchOn::Tag(variable) => SwitchOn::Tag(mapped_id(variables, variable, owner)?),
                SwitchOn::Lit(variable) => SwitchOn::Lit(mapped_id(variables, variable, owner)?),
            },
            cases: cases
                .into_iter()
                .map(|Case { keys, body }| {
                    Ok(Case {
                        keys,
                        body: mapped_id(sequences, body, owner)?,
                    })
                })
                .collect::<Result<Vec<_>, Vec<Error>>>()?,
            default: default
                .map(|sequence| mapped_id(sequences, sequence, owner))
                .transpose()?,
        },
        Stmt::Loop {
            dst,
            vars,
            inits,
            body,
        } => Stmt::Loop {
            dst: dst
                .map(|dst| mapped_id(variables, dst, owner))
                .transpose()?,
            vars: vars
                .into_iter()
                .map(|variable| mapped_id(variables, variable, owner))
                .collect::<Result<Vec<_>, _>>()?,
            inits: inits
                .into_iter()
                .map(|operand| remap_operand(operand, variables, owner))
                .collect::<Result<Vec<_>, _>>()?,
            body: mapped_id(sequences, body, owner)?,
        },
        Stmt::Block { dst, label, body } => Stmt::Block {
            dst: dst
                .map(|dst| mapped_id(variables, dst, owner))
                .transpose()?,
            label: mapped_id(labels, label, owner)?,
            body: mapped_id(sequences, body, owner)?,
        },
        Stmt::Protect { dst, body, cleanup } => Stmt::Protect {
            dst: dst
                .map(|dst| mapped_id(variables, dst, owner))
                .transpose()?,
            body: mapped_id(sequences, body, owner)?,
            cleanup: mapped_id(sequences, cleanup, owner)?,
        },
        Stmt::Dup(variable) => Stmt::Dup(mapped_id(variables, variable, owner)?),
        Stmt::Drop(variable) => Stmt::Drop(mapped_id(variables, variable, owner)?),
    })
}

fn remap_suspend(
    suspend: Suspend,
    variables: &HashMap<VarId, VarId>,
    owner: &str,
) -> Result<Suspend, Vec<Error>> {
    Ok(Suspend {
        state: suspend.state,
        saved: suspend
            .saved
            .into_iter()
            .map(|variable| mapped_id(variables, variable, owner))
            .collect::<Result<Vec<_>, _>>()?,
    })
}

fn remap_term(
    term: Term,
    variables: &HashMap<VarId, VarId>,
    labels: &HashMap<LabelId, LabelId>,
    owner: &str,
) -> Result<Term, Vec<Error>> {
    Ok(match term {
        Term::Yield(value) => Term::Yield(
            value
                .map(|value| remap_operand(value, variables, owner))
                .transpose()?,
        ),
        Term::Return(value) => Term::Return(
            value
                .map(|value| remap_operand(value, variables, owner))
                .transpose()?,
        ),
        Term::Fail(value) => Term::Fail(remap_operand(value, variables, owner)?),
        Term::Break { label, value } => Term::Break {
            label: mapped_id(labels, label, owner)?,
            value: value
                .map(|value| remap_operand(value, variables, owner))
                .transpose()?,
        },
        Term::Recur(values) => Term::Recur(
            values
                .into_iter()
                .map(|value| remap_operand(value, variables, owner))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Term::Defect(value) => Term::Defect(remap_operand(value, variables, owner)?),
        Term::Unwind => Term::Unwind,
        Term::Unreachable => Term::Unreachable,
    })
}

fn remap_operand(
    operand: Operand,
    variables: &HashMap<VarId, VarId>,
    owner: &str,
) -> Result<Operand, Vec<Error>> {
    Ok(match operand {
        Operand::Var(variable) => Operand::Var(mapped_id(variables, variable, owner)?),
        Operand::Const(value) => Operand::Const(value),
    })
}

fn mapped_id<K: Copy + std::hash::Hash + Eq, V: Copy>(
    map: &HashMap<K, V>,
    id: K,
    owner: &str,
) -> Result<V, Vec<Error>> {
    map.get(&id)
        .copied()
        .ok_or_else(|| invalid_flow_ir(owner, "closure body references an unmapped backend IR id"))
}

fn invalid_flow_ir(function: &str, message: &str) -> Vec<Error> {
    vec![Error {
        kind: ErrorKind::InvalidFlowIr,
        message: format!("invalid backend IR in function `{function}`: {message}"),
    }]
}

pub(super) fn runtime_reachable(program: &Module, options: &crate::Options) -> HashSet<FnId> {
    runtime_reachable_without_initializers(program, options, &HashSet::new())
}

pub(super) fn runtime_reachable_without_initializers(
    program: &Module,
    options: &crate::Options,
    resolved_constants: &HashSet<FnId>,
) -> HashSet<FnId> {
    let mut pending: Vec<_> = program
        .functions
        .iter()
        .filter_map(|(id, f)| (f.exported || f.name == options.entry()).then_some(id))
        .collect();
    let mut reachable = HashSet::new();
    loop {
        while let Some(id) = pending.pop() {
            if !reachable.insert(id) {
                continue;
            }
            if resolved_constants.contains(&id) {
                continue;
            }
            let function = &program.functions[id];
            let (positions, _) = function_positions(function);
            for (stmt, value) in function.stmts.iter() {
                if !positions.contains_key(&stmt) {
                    continue;
                }
                if let Stmt::Let {
                    value:
                        Value::FnRef(target)
                        | Value::MakeClosure {
                            function: target, ..
                        }
                        | Value::Call {
                            callee: crate::contract::ir::Callee::Direct(target),
                            ..
                        },
                    ..
                } = value
                {
                    pending.push(*target);
                }
            }
        }
        // Cause rendering and suspended operation diagnostics invoke error Show
        // functions through generated C, rather than an explicit IR Call.
        let shows_causes = reachable.iter().any(|id| {
            let function = &program.functions[*id];
            let (positions, _) = function_positions(function);
            function.stmts.iter().any(|(id, statement)| {
                positions.contains_key(&id)
                    && match statement {
                        Stmt::Let {
                            value: Value::Fiber { .. },
                            ..
                        } => true,
                        Stmt::Let {
                            value:
                                Value::Call {
                                    callee: Callee::Op { effect, op, .. },
                                    ..
                                },
                            ..
                        } => program.core.effects[*effect].ops[*op].suspend,
                        _ => false,
                    }
            })
        });
        if shows_causes
            && reachable
                .iter()
                .any(|id| needs_error_abi(program, &program.functions[*id]))
        {
            for &(error, show) in &program.error_shows {
                if !reachable.contains(&show)
                    && reachable.iter().any(|id| {
                        program.functions[*id].vars.iter().any(|(_, var)| {
                        matches!(program.core.types[var.ty], Type::Enum(id, _) if id == error)
                    })
                    })
                {
                    pending.push(show);
                }
            }
        }
        if pending.is_empty() {
            break;
        }
    }
    reachable
}

fn needs_error_abi(program: &Module, function: &Function) -> bool {
    fn failing_type(
        program: &Module,
        ty: crate::contract::ir::TypeId,
        seen: &mut HashSet<crate::contract::ir::TypeId>,
    ) -> bool {
        if !seen.insert(ty) {
            return false;
        }
        match program.core.ty(ty) {
            Type::Fn(ft) => {
                ft.fails
                    || ft
                        .params
                        .iter()
                        .chain([&ft.ret])
                        .any(|&ty| failing_type(program, ty, seen))
            }
            Type::Tuple(fields) | Type::Enum(_, fields) => {
                fields.iter().any(|&ty| failing_type(program, ty, seen))
                    || match program.core.ty(ty) {
                        Type::Enum(id, _) => program.core.enums[*id]
                            .variants
                            .iter()
                            .flat_map(|variant| &variant.tys)
                            .any(|&ty| failing_type(program, ty, seen)),
                        _ => false,
                    }
            }
            Type::List(value) | Type::Cell(value) => failing_type(program, *value, seen),
            Type::Handler(effect) => program.core.effects[*effect].ops.iter().any(|operation| {
                operation.fails
                    || operation
                        .params
                        .iter()
                        .chain([&operation.ret])
                        .any(|&ty| failing_type(program, ty, seen))
            }),
            _ => false,
        }
    }
    function.fails
        || function
            .seqs
            .iter()
            .any(|(_, sequence)| matches!(sequence.term, Term::Fail(_)))
        || function.stmts.iter().any(|(_, statement)| {
            matches!(
                statement,
                Stmt::Let {
                    value: Value::Call {
                        on_fail: Some(_),
                        ..
                    } | Value::Fiber {
                        on_fail: Some(_),
                        ..
                    } | Value::IsError { .. }
                        | Value::AsError { .. },
                    ..
                }
            )
        })
        || std::iter::once(function.ret)
            .chain(function.vars.iter().map(|(_, var)| var.ty))
            .any(|ty| failing_type(program, ty, &mut HashSet::new()))
}
