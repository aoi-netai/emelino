//! Exercise v0.29 operations from optimized Flow through persisted input and C11.
#[path = "support/heap.rs"]
mod heap;
mod support;

use emelino_cli::{frontend, upstream_adapter};
use emelino_compiler::ir::{Builtin, Const, Operand, RuntimeOp, Stmt, Value};
use emelino_compiler::{BackendInput, Options, Output};
use std::path::Path;

fn input(source: &str, exports: &[&str]) -> BackendInput {
    let generated = frontend::generate_optimized(source, Path::new("main.emel")).unwrap();
    let exports = exports
        .iter()
        .map(|&n| (n.into(), n.into()))
        .collect::<Vec<_>>();
    let program = upstream_adapter::adapt(&generated.module, &exports).unwrap();
    BackendInput::new(program).unwrap()
}

fn compile(source: &str, exports: &[&str], operations: &[&str], options: Options) -> Output {
    let input = input(source, exports);
    let saved = input.to_json().unwrap();
    for op in operations {
        assert!(
            saved.contains(&format!("\"op\": \"{op}\"")),
            "missing {op} in Flow"
        );
    }
    let output = input.compile(&options).unwrap();
    assert_eq!(
        output,
        BackendInput::from_json(&saved)
            .unwrap()
            .compile(&options)
            .unwrap()
    );
    output
}

#[test]
fn ascii_conversion_and_interpolation_are_byte_exact_and_handle_overlapping_views() {
    let output = compile(
        r##"
pub fn lower(s: String) -> String { String.to_ascii_lowercase(s) }
pub fn upper(s: String) -> String { String.to_ascii_uppercase(s) }
pub fn surround(s: String) -> String { "<#{s}>#{s}" }
"##,
        &["lower", "upper", "surround"],
        &["StringAsciiLower", "StringAsciiUpper", "Concat"],
        Options::default().with_string_capacity(32),
    );
    assert!(!output.c_source.contains("emela_heap_storage"));
    support::compile_and_run(
        &output,
        r#"
#include <stdlib.h>
#include <string.h>
#include "emela_embedded.h"
#include "emela_board.h"
static int expect_capacity;
_Noreturn void emela_board_defect(EmelaDefectKind k, const char *m, uint16_t n) {
  (void)m; (void)n;
  exit(expect_capacity && k == EMELA_DEFECT_STRING_CAPACITY ? 0 : 9);
}
int main(void) {
  char b[32] = "aZ\0Äß[]";
  EmelaString s = {.data = b, .length = sizeof("aZ\0Äß[]") - 1};
  EmelaString a = upper(s, b + 1, 31);
  if (a.length != s.length || memcmp(a.data, "AZ\0Äß[]", s.length)) return 1;
  EmelaString z = lower(a, b, 32);
  if (z.length != s.length || memcmp(z.data, "az\0Äß[]", s.length)) return 2;
  EmelaString joined = surround(z, b, 32);
  if (joined.length != 2*s.length + 2 || memcmp(b, "<az\0Äß[]>az\0Äß[]", joined.length)) return 3;
  expect_capacity = 1;
  (void)surround(joined, b, 32);
  return 4;
}
"#,
    );
}

#[test]
fn fused_range_and_array_reads_keep_managed_results_and_reclaim_storage() {
    let output = heap::with_heap_audit(compile(
        r##"
import Std.Array.{Array}
pub fn check(offset: Int, index: Int) -> Bool {
  xs = Array.from_list(List.map(List.range(-2, 2), |i| "[#{offset + i}]"))
  fallback = "fallback#{offset}"
  one = Option.or(Array.get(xs, index), fallback)
  two = Array.get(xs, index) match {
    None -> fallback
    Some(x) -> x
  }
  expected = if index < 0 || index >= 4 { fallback } else { "[#{offset + index - 2}]" }
  one == expected && two == expected
}
pub fn extent(lo: Int, hi: Int) -> Int {
  Array.size(Array.from_list(List.map(List.range(lo, hi), |i| i + 1)))
}
"##,
        &["check", "extent"],
        &["ArrayMapRange", "ArrayGetOr", "ArrayLoadUnchecked"],
        Options::default()
            .with_heap_bytes(4096)
            .with_string_capacity(32),
    ));
    support::compile_and_run(
        &output,
        r#"
#include <stdlib.h>
#include "emela_embedded.h"
#include "emela_board.h"
int test_heap_empty(void);
static int expect_exhaustion;
_Noreturn void emela_board_defect(EmelaDefectKind k, const char *m, uint16_t n) {
  (void)m; (void)n;
  exit(expect_exhaustion && k == EMELA_DEFECT_HEAP_EXHAUSTED ? 0 : 9);
}
int main(void) {
  for (int n = 0; n < 50; ++n) {
    for (int i = -1; i <= 4; ++i) if (!check(n, i) || !test_heap_empty()) return 1;
  }
  if (extent(1, 1) != 0 || extent(5, -3) != 0 || extent(INT32_MAX-2, INT32_MAX) != 2) return 2;
  if (!test_heap_empty()) return 3;
  expect_exhaustion = 1;
  (void)extent(INT32_MIN, INT32_MAX);
  return 4;
}
"#,
    );
}

#[test]
fn fused_range_preserves_order_and_eager_default_evaluation() {
    let output = heap::with_heap_audit(compile(
        r#"
import Std.Array.{Array}
@external(c, "observe")
fn observe(i: Int) -> Int uses {}
pub fn read(index: Int, hi: Int) -> Int {
  xs = Array.from_list(List.map(List.range(1, hi), |i| observe(i)))
  Option.or(Array.get(xs, index), observe(9))
}
"#,
        &["read"],
        &["ArrayMapRange", "ArrayGetOr"],
        Options::default().with_heap_bytes(2048),
    ));
    support::compile_and_run(
        &output,
        r#"
#include <stdlib.h>
#include "emela_embedded.h"
#include "emela_board.h"
int test_heap_empty(void);
static int trace;
int32_t observe(int32_t n) { trace = 10 * trace + n; return n; }
_Noreturn void emela_board_defect(EmelaDefectKind k, const char *m, uint16_t n) {
  (void)k; (void)m; (void)n; abort();
}
int main(void) {
  if (read(1, 4) != 2 || trace != 1239 || !test_heap_empty()) return 1;
  trace = 0;
  if (read(-1, 4) != 9 || trace != 1239 || !test_heap_empty()) return 2;
  trace = 0;
  if (read(0, -2) != 9 || trace != 9 || !test_heap_empty()) return 3;
  return 0;
}
"#,
    );
}

#[test]
fn invalid_fused_operands_are_rejected_before_emission() {
    let source = r##"
import Std.Array.{Array}
pub fn show(i: Int) -> String {
  xs = Array.from_list(List.map(List.range(0, i), |x| x + 1))
  n = Option.or(Array.get(xs, i), 0)
  "[#{n}]"
}
"##;
    let input = input(source, &["show"]);
    let mut checked = 0;
    for (id, f) in input.program().functions.iter() {
        for (statement, stmt) in f.stmts.iter() {
            let Stmt::Let { value, .. } = stmt else {
                continue;
            };
            let mut invalid = value.clone();
            match &mut invalid {
                Value::Builtin {
                    op: Builtin::ArrayMapRange,
                    args,
                } => args[2] = Operand::Const(Const::Int(0)),
                Value::Builtin {
                    op: Builtin::ArrayGetOr,
                    args,
                } => args[2] = Operand::Const(Const::Bool(false)),
                Value::Runtime {
                    op: RuntimeOp::Concat,
                    args,
                } => args.truncate(1),
                _ => continue,
            }
            let mut program = input.program().clone();
            let Stmt::Let { value, .. } = &mut program.functions[id].stmts[statement] else {
                unreachable!()
            };
            *value = invalid;
            let failed = BackendInput::new(program)
                .and_then(|i| i.compile(&Options::default().with_heap_bytes(2048)))
                .unwrap_err();
            assert_eq!(failed[0].kind, emelino_compiler::ErrorKind::InvalidFlowIr);
            checked += 1;
        }
    }
    assert_eq!(checked, 3);
}
