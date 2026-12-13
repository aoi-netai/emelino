//! Loop identity edges preserve ownership while eliminating redundant traffic.
#[path = "support/heap.rs"]
mod heap;
mod support;

use emelino_compiler::{Options, Output};

const DEFECT: &str = r#"
#include <stdlib.h>
#include "emela_embedded.h"
#include "emela_board.h"
_Noreturn void emela_board_defect(EmelaDefectKind k, const char *m, uint16_t n) {
  (void)k; (void)m; (void)n; abort();
}
"#;

fn with_reference_counts(mut output: Output) -> Output {
    let source = &mut output
        .files
        .iter_mut()
        .find(|file| file.path == "emela_embedded.c")
        .unwrap()
        .contents;
    let signature = "static inline EMELA_UNUSED void emela_heap_retain(void *value) {";
    assert_eq!(source.matches(signature).count(), 1);
    *source = format!(
        "static unsigned test_retains;\n{}",
        source.replace(
            signature,
            &format!("{signature}\n  if (value != NULL) {{ ++test_retains; }}"),
        )
    );
    source.push_str("\nvoid test_reset_retains(void) { test_retains = 0; }\nunsigned test_retains_count(void) { return test_retains; }\n");
    output.c_source = source.clone();
    output
}

#[test]
fn invariant_array_reference_traffic_does_not_grow_with_the_element_count() {
    let source = r#"
import Std.Array.{Array}
fn scan(a: Array[Int], left: Int, acc: Int) -> Int {
  if left <= 0 { acc } else {
    scan(a, left - 1, Array.fold(a, acc, |s, x| s * 33 + x))
  }
}
pub fn make(n: Int) -> Array[Int] { Array.from_list(List.range(0, n)) }
pub fn run(a: Array[Int], passes: Int, seed: Int) -> Int { scan(a, passes, seed) }
"#;
    let output = with_reference_counts(heap::with_heap_audit(support::compile(
        source,
        &[("make", "make"), ("run", "run")],
        &Options::default().with_heap_bytes(32768),
    )));
    support::compile_and_run(
        &output,
        &format!(
            "{DEFECT}\n{}",
            r#"
int test_heap_empty(void);
void test_reset_retains(void);
unsigned test_retains_count(void);
static int32_t expected(int n, int passes, int seed) {
  uint32_t sum = (uint32_t)seed;
  for (int p = 0; p < passes; ++p)
    for (int i = 0; i < n; ++i) sum = sum * 33u + (uint32_t)i;
  return (int32_t)sum;
}
int main(void) {
  for (int repeat = 0; repeat < 20; ++repeat) {
    void *small = make(4), *large = make(128);
    test_reset_retains();
    if (run(small, 8, repeat) != expected(4, 8, repeat)) return 1;
    unsigned first = test_retains_count();
    test_reset_retains();
    if (run(large, 8, repeat) != expected(128, 8, repeat)) return 2;
    unsigned second = test_retains_count();
    /* The fold still borrows at call entry, but each element needs no new ref. */
    if (first != second || second > 100) return 3;
    if (run(small, 0, repeat) != repeat) return 4;
    emela_embedded_release(small); emela_embedded_release(large);
    if (!test_heap_empty()) return 5;
  }
  return 0;
}
"#
        ),
    );
}

#[test]
fn borrowed_aliases_swaps_shared_updates_and_failure_cleanup_keep_their_owners() {
    let source = r#"
import Std.Array.{Array}
error Done(value: Int)
fn read(a: Array[Int]) -> Int { Array.get(a, 0) |> Option.or(-1) }
fn swap(a: Array[Int], b: Array[Int], keep: Array[Int], left: Int) -> Int {
  if left <= 0 { read(a) * 100 + read(b) * 10 + read(keep) }
  else { swap(b, a, keep, left - 1) }
}
fn change(a: Array[Int], keep: Array[Int], left: Int) -> Int {
  if left <= 0 { read(a) * 10 + read(keep) }
  else { change(Array.set(a, 0, left), keep, left - 1) }
}
fn fail_loop(xs: List[String], left: Int) -> Int fails Done {
  if left <= 0 { fail Done(List.length(xs)) } else { fail_loop(xs, left - 1) }
}
pub fn make(n: Int) -> Array[Int] { Array.from_list([n]) }
pub fn first(a: Array[Int]) -> Int { read(a) }
pub fn rotate(a: Array[Int], b: Array[Int], n: Int) -> Int { swap(a, b, a, n) }
pub fn update(a: Array[Int], n: Int) -> Int {
  reader = || read(a)
  result = change(a, a, n)
  result + reader() * 100
}
pub fn recovered(n: Int) -> Int {
  values = ["first#{n}", "second#{n}", "tail"]
  fail_loop(values, 1000) escape { Done(value) -> value }
}
"#;
    let output = heap::with_heap_audit(support::compile(
        source,
        &[
            ("make", "make"),
            ("first", "first"),
            ("rotate", "rotate"),
            ("update", "update"),
            ("recovered", "recovered"),
        ],
        &Options::default().with_heap_bytes(8192),
    ));
    support::compile_and_run(
        &output,
        &format!(
            "{DEFECT}\n{}",
            r#"
int test_heap_empty(void);
size_t test_heap_used(void);
int main(void) {
  void *a = make(1), *b = make(2), *shared = make(7);
  size_t baseline = test_heap_used();
  for (int n = 0; n < 200; ++n) {
    if (rotate(a, b, n) != ((n & 1) ? 211 : 121)) return 1;
    if (rotate(a, a, n) != 111) return 2;
    if (update(shared, n) != (n == 0 ? 777 : 717)) return 3;
    if (first(a) != 1 || first(b) != 2 || first(shared) != 7) return 4;
    if (recovered(n) != 3) return 5;
    if (test_heap_used() != baseline) return 6;
  }
  emela_embedded_release(a); emela_embedded_release(b); emela_embedded_release(shared);
  return !test_heap_empty();
}
"#
        ),
    );
}
