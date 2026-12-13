//! Leaf Int-cell accessors borrow from their owning environment during a call.
#[path = "support/heap.rs"]
mod heap;
mod support;

use emelino_compiler::{BackendInput, Options, Output, ir::*};
use std::path::Path;

fn audit_cell_retains(mut output: Output) -> Output {
    let source = &mut output
        .files
        .iter_mut()
        .find(|f| f.path == "emela_embedded.c")
        .unwrap()
        .contents;
    let cell_kind = |storage: &str| {
        let marker = format!("emela_heap_allocate(sizeof({storage}), UINT32_C(");
        source
            .split_once(&marker)
            .map(|(_, suffix)| suffix.split_once(')').unwrap().0.to_owned())
    };
    let int_kind = cell_kind("int32_t").expect("missing Int cell allocation");
    let string_counter = cell_kind("EmelaString")
        .map(|kind| {
            format!(
                "if (emela_heap_header(value)->kind == UINT32_C({kind})) ++test_string_retains;"
            )
        })
        .unwrap_or_default();
    let signature = "static inline EMELA_UNUSED void emela_heap_retain(void *value) {";
    assert_eq!(source.matches(signature).count(), 1);
    *source = format!("static unsigned test_int_retains, test_string_retains;\n{source}");
    *source = source.replace(signature, &format!("{signature}\n  if (value != NULL) {{ if (emela_heap_header(value)->kind == UINT32_C({int_kind})) ++test_int_retains; {string_counter} }}"));
    source.push_str(
        r#"
void test_reset(void) { test_int_retains = test_string_retains = 0; }
unsigned test_int_cell_retains(void) { return test_int_retains; }
unsigned test_string_cell_retains(void) { return test_string_retains; }
"#,
    );
    output.c_source = source.clone();
    output
}

#[test]
fn redefining_a_captured_cell_in_saved_ir_uses_owned_fallback() {
    let source = r#"
import Std.State.{State}
pub fn original(seed: Int) -> Int {
  (read, final) = State.run(seed, || (use State[Int]).get())
  read * 100 + final
}
pub fn redefined(seed: Int) -> Int {
  (read, final) = State.run(seed, || (use State[Int]).get())
  read * 100 + final
}
"#;
    let generated = emelino_cli::frontend::generate(source, Path::new("main.emel")).unwrap();
    let mut program = emelino_cli::upstream_adapter::adapt(
        &generated.module,
        &[
            ("original".into(), "original".into()),
            ("redefined".into(), "redefined".into()),
        ],
    )
    .unwrap();
    let (_, function) = program
        .functions
        .iter_mut()
        .find(|(_, f)| f.export_symbol.as_deref() == Some("redefined"))
        .unwrap();
    let getters: Vec<_> = function
        .stmts
        .iter()
        .filter_map(|(_, statement)| {
            let Stmt::Let {
                value: Value::Closure(closure),
                ..
            } = statement
            else {
                return None;
            };
            let [cell] = closure.captures.as_slice() else {
                return None;
            };
            let body = &function.seqs[closure.body];
            let [read] = body.stmts.as_slice() else {
                return None;
            };
            matches!(&function.stmts[*read], Stmt::Let {
            value: Value::Builtin { op: Builtin::CellGet, args }, ..
        } if args.as_slice() == [Operand::Var(*cell)])
            .then_some((closure.body, *cell))
        })
        .collect();
    let [(body, cell)] = getters.as_slice() else {
        panic!("expected one State getter");
    };
    let replace = function.stmts.alloc(Stmt::Let {
        dst: Some(*cell),
        value: Value::Builtin {
            op: Builtin::CellNew,
            args: vec![Operand::Const(Const::Int(42))],
        },
        on_defect: None,
        on_suspend: None,
    });
    function.seqs[*body].stmts.insert(0, replace);
    let input = BackendInput::new(program).unwrap();
    let options = Options::default().with_heap_bytes(4096);
    let output = input.compile(&options).unwrap();
    assert_eq!(
        output,
        BackendInput::from_json(&input.to_json().unwrap())
            .unwrap()
            .compile(&options)
            .unwrap()
    );
    let output = audit_cell_retains(heap::with_heap_audit(output));
    support::compile_and_run(
        &output,
        r#"
#include <stdlib.h>
#include "emela_embedded.h"
#include "emela_board.h"
int test_heap_empty(void);
void test_reset(void);
unsigned test_int_cell_retains(void);
_Noreturn void emela_board_defect(EmelaDefectKind k, const char *m, uint16_t n) {
  (void)k; (void)m; (void)n; abort();
}
int main(void) {
  for (int seed = -500; seed < 500; ++seed) {
    test_reset();
    if (original(seed) != seed * 101 || !test_heap_empty()) return 1;
    unsigned borrowed = test_int_cell_retains();
    test_reset();
    /* Only the getter's local cell is replaced; State.run still owns seed. */
    if (redefined(seed) != 4200 + seed || !test_heap_empty()) return 2;
    if (test_int_cell_retains() != borrowed + 1) return 3;
  }
  return 0;
}
"#,
    );
}

#[test]
fn int_state_leaf_accessors_borrow_while_updaters_and_managed_cells_keep_ownership() {
    let source = format!(
        "{}\n{}",
        include_str!("../../../benchmarks/runtime/cases/state.emel"),
        r#"
fn update_many(n: Int) -> () uses State[Int] {
  if n > 0 { (use State[Int]).update(|value| value + 1)
    update_many(n - 1) }
}
pub fn updates(n: Int) -> Int {
  State.run(0, || update_many(n)) match { (_, result) -> result }
}
fn strings(n: Int) -> () uses State[String] {
  if n > 0 { s = use State[String]
    s.set(s.get())
    strings(n - 1) }
}
pub fn managed(n: Int) -> Bool {
  State.run("stable", || strings(n)) match { (_, result) -> result == "stable" }
}
"#
    );
    let output = audit_cell_retains(heap::with_heap_audit(support::compile(
        &source,
        &[
            ("bench", "bench"),
            ("updates", "updates"),
            ("managed", "managed"),
        ],
        &Options::default().with_heap_bytes(8192),
    )));
    support::compile_and_run(
        &output,
        r#"
#include <stdlib.h>
#include "emela_embedded.h"
#include "emela_board.h"
int test_heap_empty(void);
void test_reset(void);
unsigned test_int_cell_retains(void), test_string_cell_retains(void);
_Noreturn void emela_board_defect(EmelaDefectKind k, const char *m, uint16_t n) {
  (void)k; (void)m; (void)n; abort();
}
static int32_t reference(int n, int32_t seed) {
  uint32_t value = (uint32_t)seed;
  for (int i = 0; i < n; ++i) value = value * UINT32_C(1664525) + UINT32_C(1013904223);
  return (int32_t)value;
}
int main(void) {
  test_reset(); (void)bench(0, 17); unsigned leaf_base = test_int_cell_retains();
  test_reset(); (void)updates(0); unsigned update_base = test_int_cell_retains();
  test_reset(); (void)managed(0); unsigned string_base = test_string_cell_retains();
  for (int n = 0; n < 100; ++n) {
    test_reset();
    if (bench(n, n - 50) != reference(n, n - 50) || !test_heap_empty()) return 1;
    if (test_int_cell_retains() != leaf_base) return 2;
    test_reset();
    if (updates(n) != n || !test_heap_empty()) return 3;
    if (test_int_cell_retains() != update_base + (unsigned)n) return 4;
    test_reset();
    if (!managed(n) || !test_heap_empty()) return 5;
    if (test_string_cell_retains() != string_base + 2u * (unsigned)n) return 6;
  }
  test_reset();
  if (bench(10000, 17) != reference(10000, 17) || !test_heap_empty()) return 7;
  return test_int_cell_retains() != leaf_base;
}
"#,
    );
}
