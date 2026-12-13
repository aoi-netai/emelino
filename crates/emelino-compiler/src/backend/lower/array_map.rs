//! Recognize an Int array map by its complete owned-IR algorithm, not its name.
//! The four functions below must contain exactly map/reverse/list-walk operations.
//! Unknown frontend shapes remain ordinary functions and retain their semantics.
use super::*;

pub(super) fn recognize(program: &Program) -> HashSet<FnId> {
    program
        .functions
        .iter()
        .filter_map(|(id, f)| map(program, f).then_some(id))
        .collect()
}

fn ordinary(
    f: &Function,
    variables: usize,
    statements: usize,
    sequences: usize,
    labels: usize,
) -> bool {
    !f.fails
        && !f.suspends
        && !f.constant
        && f.external.is_none()
        && f.derivation.is_none()
        && f.env.is_none()
        && f.vars.len() == variables
        && f.stmts.len() == statements
        && f.seqs.len() == sequences
        && f.labels.len() == labels
}

fn unique(ids: &[VarId]) -> bool {
    ids.iter().copied().collect::<HashSet<_>>().len() == ids.len()
}
fn var(v: VarId) -> Operand {
    Operand::Var(v)
}
fn int(n: i32) -> Operand {
    Operand::Const(Const::Int(n))
}
fn binding(f: &Function, id: StmtId) -> Option<(VarId, &Value)> {
    match &f.stmts[id] {
        Stmt::Let {
            dst: Some(dst),
            value,
            on_defect: None,
            on_suspend: None,
        } => Some((*dst, value)),
        _ => None,
    }
}
fn empty(value: &Value) -> bool {
    matches!(value, Value::List { elems, tail: None } if elems.is_empty())
}
fn call(value: &Value, expected: &[Operand]) -> Option<FnId> {
    match value {
        Value::Call {
            callee: Callee::Direct(id),
            args,
            suspends: false,
            on_fail: None,
        } if args == expected => Some(*id),
        _ => None,
    }
}
fn list_type(program: &Program, f: &Function, variable: VarId) -> bool {
    matches!(
        program.core.ty(f.vars[variable].ty),
        Type::List(TypeId::INT)
    )
}

fn map(program: &Program, f: &Function) -> bool {
    let Some(body) = f.body else {
        return false;
    };
    let [a, callback] = f.params.as_slice() else {
        return false;
    };
    if !ordinary(f, 6, 4, 1, 0)
        || f.ret != f.vars[*a].ty
        || !matches!(program.core.ty(f.ret), Type::Array(TypeId::INT))
    {
        return false;
    }
    let Type::Fn(ft) = program.core.ty(f.vars[*callback].ty) else {
        return false;
    };
    if ft.params != [TypeId::INT] || ft.ret != TypeId::INT || ft.fails || ft.suspends || ft.uses {
        return false;
    }
    let [s0, s1, s2, s3] = f.seqs[body].stmts.as_slice() else {
        return false;
    };
    let Some((nil, v0)) = binding(f, *s0) else {
        return false;
    };
    let Some((mapped, v1)) = binding(f, *s1) else {
        return false;
    };
    let Some((reversed, v2)) = binding(f, *s2) else {
        return false;
    };
    let Some((result, v3)) = binding(f, *s3) else {
        return false;
    };
    let Some(map_from) = call(v1, &[var(*a), var(*callback), int(0), var(nil)]) else {
        return false;
    };
    let Some(reverse) = call(v2, &[var(mapped)]) else {
        return false;
    };
    empty(v0)
        && list_type(program, f, nil)
        && unique(&[*a, *callback, nil, mapped, reversed, result])
        && matches!(v3, Value::Builtin { op: Builtin::ArrayFromList, args } if args == &[var(reversed)])
        && f.seqs[body].term == Term::Return(Some(var(result)))
        && map_walk(
            program,
            &program.functions[map_from],
            f.vars[*a].ty,
            f.vars[*callback].ty,
        )
        && reverse_list(program, &program.functions[reverse])
}

fn reverse_list(program: &Program, f: &Function) -> bool {
    let Some(body) = f.body else {
        return false;
    };
    let [xs] = f.params.as_slice() else {
        return false;
    };
    if !ordinary(f, 3, 2, 1, 0) || !list_type(program, f, *xs) || f.ret != f.vars[*xs].ty {
        return false;
    }
    let [s0, s1] = f.seqs[body].stmts.as_slice() else {
        return false;
    };
    let Some((nil, v0)) = binding(f, *s0) else {
        return false;
    };
    let Some((result, v1)) = binding(f, *s1) else {
        return false;
    };
    let Some(walk) = call(v1, &[var(*xs), var(nil)]) else {
        return false;
    };
    empty(v0)
        && unique(&[*xs, nil, result])
        && f.seqs[body].term == Term::Return(Some(var(result)))
        && reverse_walk(program, &program.functions[walk])
}

fn reverse_walk(program: &Program, f: &Function) -> bool {
    let Some(body) = f.body else {
        return false;
    };
    let [xs, acc] = f.params.as_slice() else {
        return false;
    };
    if !ordinary(f, 10, 7, 5, 1)
        || !list_type(program, f, *xs)
        || f.vars[*acc].ty != f.ret
        || f.ret != f.vars[*xs].ty
    {
        return false;
    }
    let [loop_id] = f.seqs[body].stmts.as_slice() else {
        return false;
    };
    let Stmt::Loop {
        dst: Some(result),
        vars,
        inits,
        body: loop_body,
    } = &f.stmts[*loop_id]
    else {
        return false;
    };
    let [lx, la] = vars.as_slice() else {
        return false;
    };
    if inits != &[var(*xs), var(*acc)] || f.seqs[body].term != Term::Return(Some(var(*result))) {
        return false;
    }
    let [block_id] = f.seqs[*loop_body].stmts.as_slice() else {
        return false;
    };
    let Stmt::Block {
        dst: Some(block_result),
        label,
        body: block_body,
    } = &f.stmts[*block_id]
    else {
        return false;
    };
    if f.seqs[*loop_body].term != Term::Yield(Some(var(*block_result))) {
        return false;
    }
    let [empty_id, if_id] = f.seqs[*block_body].stmts.as_slice() else {
        return false;
    };
    let Some((is_empty, v0)) = binding(f, *empty_id) else {
        return false;
    };
    if v0 != &Value::ListIsEmpty(*lx) || f.seqs[*block_body].term != Term::Unreachable {
        return false;
    }
    let Stmt::If {
        dst: None,
        cond,
        then,
        else_,
    } = &f.stmts[*if_id]
    else {
        return false;
    };
    if cond != &var(is_empty)
        || !f.seqs[*then].stmts.is_empty()
        || f.seqs[*then].term
            != (Term::Break {
                label: *label,
                value: Some(var(*la)),
            })
    {
        return false;
    }
    let [head_id, tail_id, cons_id] = f.seqs[*else_].stmts.as_slice() else {
        return false;
    };
    let Some((head, v1)) = binding(f, *head_id) else {
        return false;
    };
    let Some((tail, v2)) = binding(f, *tail_id) else {
        return false;
    };
    let Some((cons, v3)) = binding(f, *cons_id) else {
        return false;
    };
    unique(&[
        *xs,
        *acc,
        *lx,
        *la,
        is_empty,
        head,
        tail,
        cons,
        *block_result,
        *result,
    ]) && v1 == &Value::ListHead(*lx)
        && v2 == &Value::ListTail(*lx)
        && matches!(v3, Value::List { elems, tail: Some(t) } if elems == &[var(head)] && t == &var(*la))
        && f.seqs[*else_].term == Term::Recur(vec![var(tail), var(cons)])
}

fn map_walk(program: &Program, f: &Function, array_type: TypeId, callback_type: TypeId) -> bool {
    let Some(body) = f.body else {
        return false;
    };
    let [a, callback, i, acc] = f.params.as_slice() else {
        return false;
    };
    if !ordinary(f, 17, 9, 5, 1)
        || f.vars[*a].ty != array_type
        || f.vars[*callback].ty != callback_type
        || f.vars[*i].ty != TypeId::INT
        || !list_type(program, f, *acc)
        || f.ret != f.vars[*acc].ty
    {
        return false;
    }
    let [ev_id, loop_id] = f.seqs[body].stmts.as_slice() else {
        return false;
    };
    let Some((ev, v0)) = binding(f, *ev_id) else {
        return false;
    };
    if !matches!(v0, Value::EvExtend { base: None, bindings } if bindings.is_empty()) {
        return false;
    }
    let Stmt::Loop {
        dst: Some(result),
        vars,
        inits,
        body: loop_body,
    } = &f.stmts[*loop_id]
    else {
        return false;
    };
    let [la, lf, li, lacc, lev] = vars.as_slice() else {
        return false;
    };
    if inits != &[var(*a), var(*callback), var(*i), var(*acc), var(ev)]
        || f.seqs[body].term != Term::Return(Some(var(*result)))
    {
        return false;
    }
    let [get_id, block_id] = f.seqs[*loop_body].stmts.as_slice() else {
        return false;
    };
    let Some((option, v1)) = binding(f, *get_id) else {
        return false;
    };
    if !matches!(v1, Value::Builtin { op: Builtin::ArrayGet, args } if args == &[var(*la),var(*li)])
    {
        return false;
    }
    let Type::Enum(option_id, parameters) = program.core.ty(f.vars[option].ty) else {
        return false;
    };
    let definition = &program.core.enums[*option_id];
    if parameters != &[TypeId::INT]
        || definition.variants.len() != 2
        || definition.variants[0].name != "Some"
        || definition.variants[1].name != "None"
    {
        return false;
    }
    let Stmt::Block {
        dst: Some(block_result),
        label,
        body: block_body,
    } = &f.stmts[*block_id]
    else {
        return false;
    };
    if f.seqs[*loop_body].term != Term::Yield(Some(var(*block_result))) {
        return false;
    }
    let [switch_id] = f.seqs[*block_body].stmts.as_slice() else {
        return false;
    };
    let Stmt::Switch {
        dst: None,
        on: SwitchOn::Tag(on),
        cases,
        default: None,
    } = &f.stmts[*switch_id]
    else {
        return false;
    };
    if *on != option || f.seqs[*block_body].term != Term::Unreachable {
        return false;
    }
    let [some, none] = cases.as_slice() else {
        return false;
    };
    if some.keys != [CaseKey::Variant(0)]
        || none.keys != [CaseKey::Variant(1)]
        || !f.seqs[none.body].stmts.is_empty()
        || f.seqs[none.body].term
            != (Term::Break {
                label: *label,
                value: Some(var(*lacc)),
            })
    {
        return false;
    }
    let [field_id, add_id, call_id, cons_id] = f.seqs[some.body].stmts.as_slice() else {
        return false;
    };
    let Some((element, v2)) = binding(f, *field_id) else {
        return false;
    };
    let Some((next, v3)) = binding(f, *add_id) else {
        return false;
    };
    let Some((mapped, v4)) = binding(f, *call_id) else {
        return false;
    };
    let Some((cons, v5)) = binding(f, *cons_id) else {
        return false;
    };
    // A pure specialization of an effect-polymorphic map can retain the evidence
    // parameter. It must receive precisely the empty table carried by this loop.
    let mut callback_args = vec![var(element)];
    if matches!(program.core.ty(callback_type), Type::Fn(ft) if ft.ev) {
        callback_args.push(var(*lev));
    }
    unique(&[
        *a,
        *callback,
        *i,
        *acc,
        ev,
        *la,
        *lf,
        *li,
        *lacc,
        *lev,
        option,
        element,
        next,
        mapped,
        cons,
        *block_result,
        *result,
    ]) && matches!(v2, Value::Field { base, ctor, index: 0 } if *base == option && ctor.enum_id == *option_id && ctor.variant == 0)
        && matches!(v3, Value::Prim { op: PrimOp::Add, ty: PrimTy::I32, args } if args == &[var(*li),int(1)])
        && matches!(v4, Value::Call { callee: Callee::Indirect(c), args, suspends: false, on_fail: None } if *c == *lf && args == &callback_args)
        && matches!(v5, Value::List { elems, tail: Some(t) } if elems == &[var(mapped)] && t == &var(*lacc))
        && f.seqs[some.body].term
            == Term::Recur(vec![var(*la), var(*lf), var(next), var(cons), var(*lev)])
}
