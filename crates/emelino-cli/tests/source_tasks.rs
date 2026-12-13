//! v0.29 task handlers and independently allocated Deferreds through saved IR and C11.
#[path = "support/heap.rs"]
mod heap;
mod support;
use emelino_compiler::{BackendInput, Options, Output};

fn options() -> Options {
    Options::default()
        .with_heap_bytes(32768)
        .with_frame_bytes(2048)
        .with_frame_capacity(48)
        .with_fiber_capacity(12)
        .with_deferred_capacity(4)
}

fn run(source: &str) {
    check(support::compile(
        source,
        &[("answer", "answer")],
        &options(),
    ));
}

fn check(output: Output) {
    let output = heap::with_heap_audit(output);
    support::compile_and_run(
        &output,
        r#"
#include <stdlib.h>
#include <stdio.h>
#include "emela_embedded.h"
#include "emela_board.h"
int test_heap_empty(void);
_Noreturn void emela_board_defect(EmelaDefectKind k,const char*m,uint16_t n){
  fprintf(stderr, "unexpected defect %d: %.*s\n", k, n, m);
  abort();
}
int main(void) {
  for (int i = 0; i < 32; i++) {
    int32_t result = 0;
    EmelaFiber f = answer_start(&result);
    for (int budget = 200; !emela_fiber_done(f); budget--)
      if (budget == 0 || !emela_scheduler_run(1)) return 1;
    emela_fiber_release(f);
    if (!result) return 2;
    if (!test_heap_empty()) return 3;
  }
  return 0;
}
"#,
    );
}

#[test]
fn group_waits_share_one_result_and_cancel_unfinished_tasks() {
    run(r#"
import Std.Task
import Std.Deferred.{Deferred}
pub fn answer() -> Bool uses { Async } {
  with ready = Deferred[String], stopped = Deferred[Int], never = Deferred[Int] {
    n = with tasks = Task.Group {
      a = tasks.start(|| ready.await())
      b = tasks.start(|| ready.await())
      tasks.start(|| stopped.complete(never.await()))
      tasks.start(|| ready.complete("value#{42}"))
      a.join() == "value42" && b.join() == a.join()
    }
    n && ready.poll() == Some("value42") && !ready.complete("other") && stopped.poll() == None
  }
}
"#);
}

#[test]
fn background_drains_children_started_after_the_body_and_reports_failures() {
    run(r#"
import Std.Task
import Std.Cause
import Std.Deferred.{Deferred}
error Boom
pub fn answer() -> Bool uses { Async } {
  with done = Deferred[Int], reported = Deferred[Bool] {
    n = with bg = Task.Background(on_failure: |cause| {
      reported.complete(Cause.kind(cause) == Cause.Fail)
      ()
    }) {
      bg.start(|| fail Boom)
      bg.start(|| bg.start(|| { done.complete(42)
        () }))
      7
    }
    n == 7 && done.poll() == Some(42) && reported.poll() == Some(True)
  }
}
"#);
}

#[test]
fn background_waits_even_when_its_body_fails() {
    run(r#"
import Std.Task
import Std.Deferred.{Deferred}
error Boom
pub fn answer() -> Bool uses { Async } {
  with done = Deferred[Int] {
    n = (with bg = Task.Background(on_failure: |_| ()) {
      bg.start(|| { done.complete(42)
        () })
      fail Boom
    }) escape { Boom -> 7 }
    n == 7 && done.poll() == Some(42)
  }
}
"#);
}

#[test]
fn raw_background_keeps_the_first_task_failure_while_the_body_releases() {
    use emelino_compiler::ir::{FiberOp, Stmt, Value};

    // Normal Background lowering wraps the child in Exit.attempt. Start with
    // Group to exercise a raw failing Fork, then set just the saved Scope flag.
    let source = r#"
import Std.Task
import Std.Cause
import Std.Exit
import Std.Deferred.{Deferred}
error ChildProblem
error ParentProblem
effect Hold {
  fn hold() -> ()
}
handler Delay: Hold {
  init { Self }
  fn hold() { () }
  release {
    ready <- Deferred[Int]
    ready.await()
    ()
  }
}
pub fn answer() -> Bool uses { Async } {
  with Deferred[Int] {
    ready <- Deferred[Int]
    Exit.attempt(|| with tasks = Task.Group {
      tasks.start(|| {
        ready.complete(1)
        fail ChildProblem
      })
      with Delay {
        fail ParentProblem
      }
    }) match {
      Exit.Success(_) -> False
      Exit.Failure(c) -> Cause.to_string(c) == "error: ChildProblem\nnote: another task also failed: error: ParentProblem"
    }
  }
}
"#;
    let flow = emelino_cli::frontend::generate(source, std::path::Path::new("main.emel")).unwrap();
    let mut program =
        emelino_cli::upstream_adapter::adapt(&flow.module, &[("answer".into(), "answer".into())])
            .unwrap();
    let mut scopes = 0;
    for (_, f) in program.functions.iter_mut() {
        for (_, statement) in f.stmts.iter_mut() {
            if let Stmt::Let {
                value:
                    Value::Fiber {
                        op: FiberOp::Scope { background, .. },
                        ..
                    },
                ..
            } = statement
            {
                assert!(!*background);
                *background = true;
                scopes += 1;
            }
        }
    }
    assert_eq!(scopes, 1);
    let saved = BackendInput::new(program).unwrap().to_json().unwrap();
    let replay = BackendInput::from_json(&saved).unwrap();
    check(replay.compile(&options()).unwrap());
}

#[test]
fn group_failure_is_a_cause_and_cancels_blocked_siblings() {
    run(r#"
import Std.Task
import Std.Cause
import Std.Exit
import Std.Deferred.{Deferred}
error Boom
pub fn answer() -> Bool uses { Async } {
  with never = Deferred[Int] {
    Exit.attempt(|| with tasks = Task.Group {
      blocked = tasks.start(|| never.await())
      tasks.start(|| fail Boom)
      blocked.join()
    }) match {
      Exit.Success(_) -> False
      Exit.Failure(c) -> Cause.kind(c) == Cause.Fail && Cause.to_string(c) == "error: Boom"
    }
  }
}
"#);
}

#[test]
fn interrupting_a_waiting_background_cancels_its_tasks_without_on_failure() {
    run(r#"
import Std.Task
import Std.Deferred.{Deferred}
pub fn answer() -> Bool uses { Async } {
  with never = Deferred[Int], ready = Deferred[Int], reported = Deferred[Bool] {
    with tasks = Task.Group {
      tasks.start(|| with bg = Task.Background(on_failure: |_| { reported.complete(True)
        () }) {
        bg.start(|| { ready.complete(42)
          never.await()
          () })
      })
      ready.await()
    }
    reported.poll() == None
  }
}
"#);
}

#[test]
fn task_combinators_preserve_value_order_and_polymorphic_arguments() {
    run(r#"
import Std.Task
pub fn answer() -> Bool uses { Async } {
  values = Task.all([|| "a#{1}", || "b#{2}"])
  doubled = Task.map([1, 2, 3], |n| 2 * n)
  pair = Task.both(|| "a#{1}", || 42)
  first = Task.race([|| 7, || 9])
  values == ["a1", "b2"] && doubled == [2, 4, 6] && pair == ("a1", 42) && first == 7
}
"#);
}

#[test]
fn groups_with_different_failure_sets_share_the_start_abi() {
    run(r#"
import Std.Task
import Std.Exit
import Std.Cause
error Boom
pub fn answer() -> Bool uses { Async } {
  value = with tasks = Task.Group {
    child = tasks.start(|| 42)
    child.join()
  }
  ok = Exit.attempt(|| with tasks = Task.Group {
    child = tasks.start(|| if value == 42 { fail Boom } else { 0 })
    child.join()
  })
  ok match {
    Exit.Success(_) -> False
    Exit.Failure(c) -> (Cause.raise(c) escape { Boom -> True })
  }
}
"#);
}

#[test]
fn independent_deferred_needs_no_group_or_async_caller() {
    let source = r#"
import Std.Deferred.{Deferred}
pub fn answer() -> Bool {
  with d = Deferred[String] {
    d.poll() == None && d.complete("v#{42}") && !d.complete("later") && d.await() == "v42" && d.poll() == Some("v42")
  }
}
"#;
    let output = heap::with_heap_audit(support::compile(
        source,
        &[("answer", "answer")],
        &Options::default()
            .with_heap_bytes(4096)
            .with_deferred_capacity(1),
    ));
    support::compile_and_run(
        &output,
        r#"
#include <stdlib.h>
#include "emela_embedded.h"
#include "emela_board.h"
int test_heap_empty(void);
_Noreturn void emela_board_defect(EmelaDefectKind k,const char*m,uint16_t n){(void)k;(void)m;(void)n;abort();}
int main(void) {
  for (int i = 0; i < 32; ++i) if (!answer() || !test_heap_empty()) return 1;
  return 0;
}
"#,
    );
}

#[test]
fn interruption_reaches_background_tasks_even_if_the_body_already_failed() {
    run(r#"
import Std.Task
import Std.Deferred.{Deferred}
error Boom
pub fn answer() -> Bool uses { Async } {
  with never = Deferred[Int], ready = Deferred[Int], reported = Deferred[Bool] {
    with tasks = Task.Group {
      tasks.start(|| (with bg = Task.Background(on_failure: |_| {
        reported.complete(True)
        ()
      }) {
        bg.start(|| {
          ready.complete(42)
          never.await()
          ()
        })
        fail Boom
      }) escape { Boom -> () })
      ready.await()
    }
    reported.poll() == None
  }
}
"#);
}

#[test]
fn task_timeout_uses_the_enclosing_clock_and_interrupts_the_loser() {
    run(r#"
import Std.Task
import Std.Clock.{Clock}
import Std.Instant.{Instant}
import Std.Deferred.{Deferred}
handler ImmediateClock: Clock {
  suspend fn sleep(ms, resume) { resume(()) }
  fn now() { Instant.from_unix_milliseconds(0) }
}
pub fn answer() -> Bool uses { Async } {
  with ImmediateClock, pending = Deferred[Int] {
    soon = Task.timeout(5, || 42)
    late = Task.timeout(5, || pending.await())
    soon == Some(42) && late == None
  }
}
"#);
}

#[test]
fn a_task_started_by_an_interrupted_release_is_cancelled_before_running() {
    run(r#"
import Std.Task.{Spawn}
import Std.Deferred.{Deferred}
effect Hold {
  fn hold() -> ()
}
handler StartOnRelease: Hold {
  init { Self }
  fn hold() { () }
  release {
    bg <- Spawn
    bg.start(|| {
      done <- Deferred[Int]
      done.complete(1)
      ()
    })
  }
}
pub fn answer() -> Bool uses { Async } {
  with Deferred[Int], never = Deferred[Int], ready = Deferred[Int] {
    with tasks = Task.Group {
      tasks.start(|| with Task.Background(on_failure: |_| ()) {
        with StartOnRelease {
          ready.complete(1)
          never.await()
          ()
        }
      })
      ready.await()
    }
    done <- Deferred[Int]
    done.poll() == None
  }
}
"#);
}

#[test]
fn joining_an_interrupted_task_during_release_preserves_the_group_error() {
    run(r#"
import Std.Task.{Task}
import Std.Deferred.{Deferred}
error Boom
effect Hold {
  fn hold() -> ()
}
handler AwaitTask(task: Task[Int]): Hold {
  init(task: Task[Int]) { Self(task:) }
  fn hold() { () }
  release {
    self.task.join()
    panic("cancelled task returned a value")
  }
}
pub fn answer() -> Bool uses { Async } {
  with never = Deferred[Int] {
    (with tasks = Task.Group {
      other = tasks.start(|| never.await())
      tasks.start(|| fail Boom)
      with AwaitTask(task: other) {
        never.await()
        False
      }
    }) escape { Boom -> True }
  }
}
"#);
}

#[test]
fn a_blocked_immediate_deferred_runs_releases_before_notifying_the_host() {
    let source = r#"
import Std.Deferred.{Deferred}
@external(c, "observe")
fn observe(i: Int) -> () uses {}
effect Hold {
  fn hold() -> ()
}
handler Guard(id: Int): Hold {
  init(id: Int) { Self(id:) }
  fn hold() { () }
  release { observe(self.id) }
}
fn wait() -> Int {
  with Guard(id: 1), d = Deferred[Int] { d.await() }
}
pub fn answer() -> Int {
  with Guard(id: 2) {
    n = wait()
    observe(3)
    n
  }
}
"#;
    let output = heap::with_heap_audit(support::compile(
        source,
        &[("answer", "answer")],
        &Options::default()
            .with_heap_bytes(4096)
            .with_deferred_capacity(1),
    ));
    support::compile_and_run(
        &output,
        r#"
#include <stdlib.h>
#include <string.h>
#include "emela_embedded.h"
#include "emela_board.h"
int test_heap_empty(void);
static int order;
void observe(int32_t i) { order = 10 * order + i; }
_Noreturn void emela_board_defect(EmelaDefectKind kind, const char *message, uint16_t n) {
  const char *expected = "immediate operation did not resume";
  if (kind != EMELA_DEFECT_PANIC || strlen(expected) != n || memcmp(expected, message, n)) exit(1);
  if (order != 12) exit(2);
  exit(test_heap_empty() ? 0 : 3);
}
int main(void) { answer(); return 4; }
"#,
    );
}

#[test]
fn task_and_deferred_capacity_exhaustion_report_a_defined_defect() {
    for source in [
        r#"
import Std.Task
pub fn answer() -> Int uses { Async } {
  with t = Task.Group { t.start(|| 1).join() }
}
"#,
        r#"
import Std.Deferred.{Deferred}
pub fn answer() -> Int uses { Async } {
  with first = Deferred[Int], second = Deferred[Int] {
    first.complete(1)
    second.complete(2)
    first.await() + second.await()
  }
}
"#,
    ] {
        let output = support::compile(
            source,
            &[("answer", "answer")],
            &Options::default()
                .with_heap_bytes(4096)
                .with_frame_bytes(2048)
                .with_deferred_capacity(1)
                .with_fiber_capacity(1),
        );
        support::compile_and_run(
            &output,
            r#"
#include <stdlib.h>
#include <string.h>
#include "emela_embedded.h"
#include "emela_board.h"
_Noreturn void emela_board_defect(EmelaDefectKind kind, const char *message, uint16_t n) {
  const char *expected = "fixed scheduler pool exhausted";
  exit(kind == EMELA_DEFECT_HEAP_EXHAUSTED && strlen(expected) == n && !memcmp(expected, message, n) ? 0 : 1);
}
int main(void) {
  int32_t result;
  (void)answer_start(&result);
  emela_scheduler_run(20);
  return 2;
}
"#,
        );
    }
}
