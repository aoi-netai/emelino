//! Direct Int map allocation counts, pointer guards, and structural fallback.
#[path = "support/heap.rs"]
mod heap;
mod support;

use emelino_compiler::{BackendInput, Options, Output, ir::*};
use std::path::Path;

const DEFECT: &str = r#"
#include <stdlib.h>
#include "emela_embedded.h"
#include "emela_board.h"
int test_heap_empty(void); unsigned test_allocations(void);
_Noreturn void emela_board_defect(EmelaDefectKind k, const char *m, uint16_t n) {
  (void)k; (void)m; (void)n; abort();
}
"#;

fn audit(output: Output) -> Output {
    let mut output = heap::with_heap_audit(output);
    let source = &mut output
        .files
        .iter_mut()
        .find(|f| f.path == "emela_embedded.c")
        .unwrap()
        .contents;
    let signature = "static void *emela_heap_allocate(size_t payload_size, uint32_t kind) {";
    assert_eq!(source.matches(signature).count(), 1);
    *source = format!(
        "static unsigned map_test_allocations;\n{}\nunsigned test_allocations(void){{return map_test_allocations;}}\n",
        source.replace(
            signature,
            &format!("{signature}\n  ++map_test_allocations;")
        )
    );
    output.c_source = source.clone();
    output
}

#[test]
fn total_scalar_maps_use_one_output_allocation_and_keep_unknown_callbacks_ordered() {
    let source = format!(
        "{}\n{}",
        include_str!("../../../benchmarks/runtime/cases/array_pipeline.emel"),
        r#"
pub fn unknown(f: fn(Int) -> Int fails {} uses {}) -> Int {
  a = Array.from_list([3, 1, 4])
  Array.fold(Array.map(a, f), 0, |sum, x| sum + x)
}
pub fn edge() -> Bool {
  a = Array.from_list([3, 1, 4])
  b = Array.map(a, |x| x * 2)
  c = Array.map(Array.empty(), |x: Int| x + 1)
  a == Array.from_list([3, 1, 4]) && b == Array.from_list([6, 2, 8]) && Array.size(c) == 0
}
"#
    );
    let exports = ["bench", "unknown", "edge"].map(|name| (name.into(), name.into()));
    for generate in [
        emelino_cli::frontend::generate,
        emelino_cli::frontend::generate_optimized,
    ] {
        let generated = generate(&source, Path::new("main.emel")).unwrap();
        let program = emelino_cli::upstream_adapter::adapt(&generated.module, &exports).unwrap();
        check_scalar_maps(compile(program));
    }
}

fn check_scalar_maps(output: Output) {
    assert!(output.c_source.contains("proved total scalar callback"));
    let signature = output
        .header
        .lines()
        .find(|l| l.contains(" unknown("))
        .unwrap();
    let function_type = signature
        .split('(')
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    support::compile_and_run(
        &output,
        &format!(
            "{DEFECT}\n{}",
            r#"
static int trace;
static int32_t foreign(void *env, int32_t value, void *evidence) {
  /* The pure specialization retains the effect-polymorphic callback ABI. */
  if (env != NULL || evidence != NULL) abort();
  trace = trace * 10 + value; return value * 2;
}
int main(void) {
  for (int i = 0; i < 100; ++i) {
    unsigned before = test_allocations();
    if (bench(256, i) != 97920 + 256 * i) return 1;
    if (test_allocations() - before != 259) return 2;
    if (!test_heap_empty() || !edge() || !test_heap_empty()) return 3;
    trace = 0;
    if (unknown((CALLBACK_TYPE){foreign, NULL}) != 16 || trace != 314) return 4;
    if (!test_heap_empty()) return 5;
  }
  return bench(0, 17) != 0 || !test_heap_empty();
}
"#
            .replace("CALLBACK_TYPE", function_type)
        ),
    );
}

#[test]
fn callbacks_with_managed_effects_and_failure_keep_the_original_path() {
    let source = r#"
import Std.Array.{Array}
import Std.State.{State}
error Oops(value: Int)
pub fn answer() -> Bool {
  a = Array.from_list([3, 1, 4])
  ordered = State.run(0, || {
    s = use State[Int]
    b = Array.map(a, |x| { s.set(s.get() * 10 + x)
      x * 2 })
    b == Array.from_list([6, 2, 8])
  }) match { (ok, trace) -> ok && trace == 314 }
  shared = State.run(a, || {
    s = use State[Array[Int]]
    b = Array.map(a, |x| {
      s.set(Array.set(s.get(), 0, 99))
      x
    })
    b == a
  }) match { (ok, updated) -> ok && Array.get(updated, 0) == Some(99) }
  texts = Array.map(a, |x| "value#{x}")
  failure = { Array.map(a, |x| if x == 1 { fail Oops(x) } else { x })
    False } escape { Oops(value) -> value == 1 }
  ordered && shared && failure && a == Array.from_list([3, 1, 4])
    && Array.to_list(texts) == ["value3", "value1", "value4"]
}

"#;
    let output = audit(support::compile(
        source,
        &[("answer", "answer")],
        &Options::default().with_heap_bytes(16384),
    ));
    assert!(!output.c_source.contains("proved total scalar callback"));
    support::compile_and_run(
        &output,
        &format!(
            "{DEFECT}\n{}",
            r#"
int main(void) {
  for (int i = 0; i < 100; ++i) if (!answer() || !test_heap_empty()) return 1;
  return 0;
}
"#
        ),
    );
}

fn program() -> Program {
    let generated = emelino_cli::frontend::generate(
        include_str!("../../../benchmarks/runtime/cases/array_pipeline.emel"),
        Path::new("main.emel"),
    )
    .unwrap();
    emelino_cli::upstream_adapter::adapt(&generated.module, &[("bench".into(), "bench".into())])
        .unwrap()
}

fn compile(program: Program) -> Output {
    let input = BackendInput::new(program).unwrap();
    let options = Options::default().with_heap_bytes(65536);
    let output = input.compile(&options).unwrap();
    assert_eq!(
        output,
        BackendInput::from_json(&input.to_json().unwrap())
            .unwrap()
            .compile(&options)
            .unwrap()
    );
    audit(output)
}

#[test]
fn recognition_is_structural_and_does_not_trust_names() {
    let mut renamed = program();
    for (index, (_, function)) in renamed.functions.iter_mut().enumerate() {
        if !function.exported {
            function.name = format!("renamed_{index}");
        }
    }
    let output = compile(renamed);
    assert!(output.c_source.contains("proved total scalar callback"));
    support::compile_and_run(
        &output,
        &format!(
            "{DEFECT}\n{}",
            r#"
int main(void) {
  if (bench(256,17) != 102272 || test_allocations() != 259 || !test_heap_empty()) return 1;
  return 0;
}
"#
        ),
    );

    let mut changed = program();
    let (_, walk) = changed
        .functions
        .iter_mut()
        .find(|(_, f)| f.name.starts_with("Std.Array.map_from"))
        .unwrap();
    for (_, statement) in walk.stmts.iter_mut() {
        if let Stmt::Let {
            value:
                Value::Prim {
                    op: PrimOp::Add,
                    args,
                    ..
                },
            ..
        } = statement
            && args.last() == Some(&Operand::Const(Const::Int(1)))
        {
            *args.last_mut().unwrap() = Operand::Const(Const::Int(2));
        }
    }
    let output = compile(changed);
    assert!(!output.c_source.contains("proved total scalar callback"));
    support::compile_and_run(
        &output,
        &format!(
            "{DEFECT}\n{}",
            r#"
int main(void) {
  /* The preserved custom map visits positions 0 and 2 rather than every element. */
  if (bench(4,1) != 8 || !test_heap_empty()) return 1;
  return 0;
}
"#
        ),
    );
}

#[test]
fn potentially_defecting_callbacks_keep_the_original_allocation_order() {
    let source = format!(
        "{}\n{}",
        include_str!("../../../benchmarks/runtime/cases/array_pipeline.emel"),
        r#"
pub fn divide() -> Int {
  a = Array.from_list([7, 9])
  Array.fold(Array.map(a, |x| x / 0), 0, |sum, x| sum + x)
}
"#
    );
    let output = audit(support::compile(
        &source,
        &[("bench", "bench"), ("divide", "divide")],
        &Options::default().with_heap_bytes(65536),
    ));
    assert!(output.c_source.contains("proved total scalar callback"));
    support::compile_and_run(
        &output,
        r#"
#include <stdlib.h>
#include "emela_embedded.h"
#include "emela_board.h"
unsigned test_allocations(void);
_Noreturn void emela_board_defect(EmelaDefectKind k, const char *m, uint16_t n) {
  (void)m; (void)n;
  /* Two input List nodes and one input Array, with no output allocated yet. */
  exit(k == EMELA_DEFECT_DIVISION_BY_ZERO && test_allocations() == 3 ? 0 : 1);
}
int main(void) { (void)divide(); return 2; }
"#,
    );
}

#[test]
fn cycle_collection_keeps_the_original_allocation_and_collection_path() {
    let source = format!(
        "import Std.State.{{State}}\n{}\n{}",
        include_str!("../../../benchmarks/runtime/cases/array_pipeline.emel"),
        r#"
pub fn cycle_capable() -> Int {
  State.run(|x: Int| x, || {
    s = use State[fn(Int) -> Int fails {} uses {}]
    s.set(|x| x + 1)
    s.get()(2)
  }) match { (value, _) -> value }
}
"#
    );
    let output = audit(support::compile(
        &source,
        &[("bench", "bench"), ("cycle_capable", "cycle_capable")],
        &Options::default().with_heap_bytes(65536),
    ));
    assert!(output.c_source.contains("emela_heap_collect_cycles"));
    assert!(!output.c_source.contains("proved total scalar callback"));
    support::compile_and_run(
        &output,
        &format!(
            "{DEFECT}\n{}",
            r#"
int main(void) {
  unsigned before = test_allocations();
  if (bench(256,17) != 102272 || test_allocations() - before != 771) return 1;
  if (!test_heap_empty() || cycle_capable() != 3 || !test_heap_empty()) return 2;
  return 0;
}
"#
        ),
    );
}
