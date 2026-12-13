use super::super::*;

pub(in crate::backend::plan) fn lower(
    context: &mut LoweringContext<'_>,
    _id: StmtId,
    statement: &Stmt,
    next: usize,
) -> Result<usize, Vec<Error>> {
    let graph = &mut *context.graph;
    let function = context.function;
    let entry = next;
    let Stmt::Switch {
        dst,
        on,
        cases,
        default,
    } = statement
    else {
        unreachable!("graph dispatch")
    };
    Ok({
        let mut labels = Vec::new();
        for case in cases {
            let pc = graph.sequence(function, case.body, *dst, entry)?;
            labels.extend(case.keys.iter().cloned().map(|key| (key, pc)));
        }
        let default = default
            .map(|seq| graph.sequence(function, seq, *dst, entry))
            .transpose()?;
        graph.add(Node::Switch(*on, labels, default))
    })
}

pub(in crate::backend::plan) fn require_runtime(
    statement: &Stmt,
    requirements: &mut crate::contract::runtime::RuntimeRequirements,
) {
    requirements.defects |= matches!(
        statement,
        Stmt::Switch {
            on: SwitchOn::Tag(_),
            default: None,
            ..
        }
    );
}
