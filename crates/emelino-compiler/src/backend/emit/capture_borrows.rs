//! Borrow the environment's Int cell only in proven leaf accessors.
//!
//! The closure environment keeps owning its cell for the call. A single scalar
//! load/store cannot release that environment, reenter user code, fail or suspend.
//! More general callbacks (including State.update) retain the owning load path.
use crate::contract::ir::{Builtin, Function, Operand, Stmt, Term, Type, TypeTable, Value, VarId};
use crate::contract::lowered::CaptureBinding;

pub(super) fn int_cell_leaf(
    function: &Function,
    captures: &[CaptureBinding],
    types: &TypeTable,
) -> Option<VarId> {
    if function.fails || function.suspends || function.constant || function.external.is_some() {
        return None;
    }
    let [capture] = captures else {
        return None;
    };
    let Type::Cell(content) = types[capture.ty] else {
        return None;
    };
    if !matches!(types[content], Type::Int) {
        return None;
    }
    let body = &function.seqs[function.body?];
    let [statement] = body.stmts.as_slice() else {
        return None;
    };
    let Stmt::Let {
        dst,
        value: Value::Builtin { op, args },
        on_defect: None,
        on_suspend: None,
    } = &function.stmts[*statement]
    else {
        return None;
    };
    match (op, args.as_slice(), dst, &body.term) {
        (
            Builtin::CellGet,
            [Operand::Var(cell)],
            Some(result),
            Term::Return(Some(Operand::Var(returned))),
        ) if *cell == capture.local
            && result == returned
            && function.params.is_empty()
            && matches!(types[function.ret], Type::Int)
            && matches!(types[function.vars[*result].ty], Type::Int) =>
        {
            Some(capture.local)
        }
        (Builtin::CellSet, [Operand::Var(cell), Operand::Var(value)], None, Term::Return(None))
            if *cell == capture.local
                && function.params.as_slice() == [*value]
                && matches!(types[function.vars[*value].ty], Type::Int)
                && matches!(types[function.ret], Type::Unit) =>
        {
            Some(capture.local)
        }
        _ => None,
    }
}
