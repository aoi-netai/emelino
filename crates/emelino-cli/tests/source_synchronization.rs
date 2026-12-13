//! v0.29 Queue and Semaphore on the fixed heap and scheduler, including persisted IR.
#[path = "support/heap.rs"]
mod heap;
mod support;

use emelino_compiler::Options;

fn check(source: &str, suspends: bool) {
    let output = heap::with_heap_audit(support::compile(
        source,
        &[("answer", "answer")],
        &Options::default()
            .with_heap_bytes(65536)
            .with_frame_bytes(4096)
            .with_frame_capacity(64)
            .with_fiber_capacity(16)
            .with_deferred_capacity(8),
    ));
    let call = if suspends {
        r#"
        EmelaFiber f = answer_start(&result);
        for (unsigned step = 0; !emela_fiber_done(f); step++) {
          if (step >= 10000 || !emela_scheduler_run(1)) return 1;
        }
        emela_fiber_release(f);
        "#
    } else {
        "result = answer();"
    };
    support::compile_and_run(
        &output,
        &format!(
            r#"
#include <stdlib.h>
#include <stdio.h>
#include "emela_embedded.h"
#include "emela_board.h"
int test_heap_empty(void);
_Noreturn void emela_board_defect(EmelaDefectKind k, const char *m, uint16_t n) {{
    fprintf(stderr, "defect %d: %.*s\n", k, n, m);
    abort();
}}
int main(void) {{
    for (int i = 0; i < 50; i++) {{
        int32_t result = 0;
        {call}
        if (!result) return 2;
        if (!test_heap_empty()) return 3;
    }}
    return 0;
}}
"#
        ),
    );
}

#[test]
fn nonblocking_queue_preserves_order_and_owns_strings_until_drain_or_drop() {
    check(
        r#"
import Std.Queue.{Queue}
pub fn answer() -> Bool {
  with q = Queue[String](capacity: 2) {
    a = q.try_offer("first#{1}")
    b = q.try_offer("second#{2}")
    full = q.try_offer("extra")
    q.close()
    q.close()
    a && b && !full && q.size() == 2 && q.poll() == Some("first1")
    && !q.try_offer("closed") && q.size() == 1
  }
}
"#,
        false,
    );
}

#[test]
fn permit_count_and_release_on_success_or_failure() {
    check(
        r#"
import Std.Semaphore.{Semaphore}
error Boom
fn boom() -> Int fails Boom { fail Boom }
pub fn answer() -> Bool {
  with s = Semaphore(permits: 3) {
    held = with p = s.Permits(n: 2) {
      p.count() == 2 && s.available() == 1
      && Semaphore.try_with_permits(s, 2, || 5) == None
    }
    result = Semaphore.with_permit(s, || boom()) escape { Boom -> 42 }
    held && result == 42 && s.available() == 3
    && Semaphore.try_with_permits(s, 3, || s.available()) == Some(0)
    && s.available() == 3
  }
}
"#,
        true,
    );
}

#[test]
fn queue_waits_close_and_direct_delivery() {
    check(
        r#"
import Std.Queue.{Queue, QueueClosed}
import Std.Task.{Task}
pub fn answer() -> Bool {
  with q = Queue[String](capacity: 1), tasks = Task.Group {
    first = tasks.start(|| q.take() escape { QueueClosed -> "closed" })
    second = tasks.start(|| q.take() escape { QueueClosed -> "closed" })
    turn = tasks.start(|| 1)
    turn.join()
    q.try_offer("direct#{7}")
    q.close()
    q.size() == 0 && first.join() == "direct7" && second.join() == "closed"
  }
}
"#,
        true,
    );
}

#[test]
fn immediately_available_operations_work_without_a_suspending_entry() {
    check(
        r#"
import Std.Semaphore.{Semaphore}
import Std.Queue.{Queue, QueueClosed}
pub fn answer() -> Bool {
  with q = Queue[()](capacity: 1), s = Semaphore(permits: 2) {
    passed = {
      q.offer(())
      q.take()
      True
    } escape { QueueClosed -> False }
    held = with p = s.Permits(n: 2) { p.count() }
    passed && held == 2 && s.available() == 2 && q.poll() == None
  }
}
"#,
        false,
    );
}

#[test]
fn blocked_offers_join_in_order_and_close_rejects_the_remaining_value() {
    check(
        r#"
import Std.Queue.{Queue, QueueClosed}
import Std.Task.{Task}
pub fn answer() -> Bool {
  with q = Queue[String](capacity: 1), tasks = Task.Group {
    q.try_offer("first")
    a = tasks.start(|| { q.offer("second#{2}")
      True } escape { QueueClosed -> False })
    b = tasks.start(|| { q.offer("third#{3}")
      False } escape { QueueClosed -> True })
    turn = tasks.start(|| 1)
    turn.join()
    val = q.poll()
    q.close()
    val == Some("first") && a.join() && b.join() && q.poll() == Some("second2") && q.size() == 0
  }
}
"#,
        true,
    );
}

#[test]
fn interrupted_offers_and_takes_leave_no_waiters_or_payloads() {
    check(
        r#"
import Std.Queue.{Queue, QueueClosed}
import Std.Task.{Task}
pub fn answer() -> Bool {
  with q = Queue[String](capacity: 1) {
    q.try_offer("first")
    with stop = Task.Group {
      stop.start(|| q.offer("discarded#{42}") escape { QueueClosed -> () })
      turn = stop.start(|| 1)
      turn.join()
    }
    first = q.poll()
    with stop = Task.Group {
      stop.start(|| q.take() escape { QueueClosed -> "empty" })
      turn = stop.start(|| 1)
      turn.join()
    }
    first == Some("first") && q.try_offer("retained") && q.poll() == Some("retained")
  }
}
"#,
        true,
    );
}

#[test]
fn cancelling_a_large_permit_request_unblocks_the_next_waiter() {
    check(
        r#"
import Std.Semaphore.{Semaphore}
import Std.Deferred.{Deferred}
import Std.Task.{Task}
pub fn answer() -> Bool {
  with s = Semaphore(permits: 2), gate = Deferred[()], done = Deferred[Int] {
    fair = with tasks = Task.Group {
      a = tasks.start(|| Semaphore.with_permit(s, || gate.await()))
      before = with stop = Task.Group {
        stop.start(|| Semaphore.with_permits(s, 2, || done.complete(0)))
        tasks.start(|| Semaphore.with_permit(s, || done.complete(42)))
        turn = stop.start(|| 1)
        turn.join()
        s.available() == 1 && Semaphore.try_with_permit(s, || 1) == None
      }
      n = done.await()
      gate.complete(())
      a.join()
      before && n == 42
    }
    fair && s.available() == 2
  }
}
"#,
        true,
    );
}

#[test]
fn cancelling_a_holder_returns_permits_without_admitting_a_cancelled_waiter() {
    check(
        r#"
import Std.Semaphore.{Semaphore}
import Std.Deferred.{Deferred}
import Std.Task.{Task}
pub fn answer() -> Bool {
  with s = Semaphore(permits: 1), held = Deferred[()], never = Deferred[()], ran = Deferred[()] {
    busy = with tasks = Task.Group {
      tasks.start(|| with _held = s.Permits(n: 1) {
        held.complete(())
        never.await()
      })
      tasks.start(|| {
        held.await()
        with _held = s.Permits(n: 1) { ran.complete(()) }
      })
      held.await()
      turn = tasks.start(|| 1)
      turn.join()
      s.available() == 0
    }
    busy && ran.poll() == None && s.available() == 1
  }
}
"#,
        true,
    );
}

#[test]
fn dropping_a_queue_releases_nested_values_and_stored_closures() {
    check(
        r#"
import Std.Queue.{Queue}
pub fn answer() -> Bool {
  with values = Queue[List[String]](capacity: 2), calls = Queue[fn() -> Int uses {}](capacity: 1) {
    values.try_offer(["x#{1}", "y#{2}"])
    values.try_offer(["z#{3}"])
    captured = "capture#{42}"
    calls.try_offer(|| String.byte_size(captured)) && values.poll() == Some(["x1", "y2"])
  }
}
"#,
        false,
    );
}

#[test]
fn invalid_counts_and_blocked_immediate_calls_report_board_defects() {
    for (expr, message) in [
        (
            "with _q = Queue[Int](capacity: (-2147483647 - 1)) { 0 }",
            "queue needs a capacity of at least 1, but got -2147483648",
        ),
        (
            "with _s = Semaphore(permits: 0) { 0 }",
            "semaphore needs at least 1 permit, but got 0",
        ),
        (
            "with s = Semaphore(permits: 3) { with p = s.Permits(n: 4) { p.count() } }",
            "`Permits` asked for 4 permits of a semaphore with 3",
        ),
        (
            "with s = Semaphore(permits: 1) { with p = s.TryPermits(n: -2) { p.count() } escape { NoPermits -> 0 } }",
            "`TryPermits` needs at least 1 permit, but got -2",
        ),
        (
            "with q = Queue[Int](capacity: 1) { q.take() escape { QueueClosed -> 0 } }",
            "immediate operation did not resume",
        ),
    ] {
        let source = format!(
            r#"
import Std.Queue.{{Queue, QueueClosed}}
import Std.Semaphore.{{Semaphore, NoPermits}}
pub fn answer() -> Int {{ {expr} }}
"#
        );
        let output = support::compile(
            &source,
            &[("answer", "answer")],
            &Options::default()
                .with_heap_bytes(16384)
                .with_frame_bytes(2048),
        );
        support::compile_and_run(
            &output,
            &format!(
                r#"
#include <stdlib.h>
#include <string.h>
#include "emela_embedded.h"
#include "emela_board.h"
_Noreturn void emela_board_defect(EmelaDefectKind k, const char *m, uint16_t n) {{
    const char *expected = "{message}";
    exit(k == EMELA_DEFECT_PANIC && strlen(expected) == n && !memcmp(m, expected, n) ? 0 : 1);
}}
int main(void) {{ answer(); return 2; }}
"#
            ),
        );
    }
}

#[test]
fn saved_ir_rejects_wrong_arity_handle_element_result_and_failure_channel() {
    use emelino_compiler::ir::{Const, FiberOp, OnFail, Operand, Stmt, Value};
    use emelino_compiler::{BackendInput, ErrorKind};
    let generated = emelino_cli::frontend::generate(
        r#"
import Std.Queue.{Queue, QueueClosed}
import Std.Semaphore.{Semaphore}
pub fn answer() -> Int {
  with q = Queue[Int](capacity: 1), s = Semaphore(permits: 2) {
    q.offer(1) escape { QueueClosed -> () }
    q.try_offer(2)
    q.poll()
    with p = s.Permits(n: 1) { p.count() + s.available() + q.size() }
  }
}
"#,
        std::path::Path::new("main.emel"),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let valid = emelino_cli::upstream_adapter::adapt(
        &generated.module,
        &[("answer".into(), "answer".into())],
    )
    .unwrap();
    for (op, altered) in [
        (FiberOp::Queue, None),
        (FiberOp::Semaphore, None),
        (FiberOp::Offer, None),
        (FiberOp::TryOffer, None),
        (FiberOp::Acquire, None),
        (FiberOp::TryAcquire, None),
        (FiberOp::Release, None),
        (FiberOp::Available, Some(FiberOp::Size)),
        (FiberOp::Size, Some(FiberOp::Available)),
        (FiberOp::Take, None),
        (FiberOp::QueuePoll, Some(FiberOp::Size)),
        (FiberOp::Close, None),
    ] {
        let mut program = valid.clone();
        let mut found = false;
        for (_, function) in program.functions.iter_mut() {
            for (_, stmt) in function.stmts.iter_mut() {
                let Stmt::Let {
                    value:
                        Value::Fiber {
                            op: actual,
                            args,
                            on_fail,
                        },
                    ..
                } = stmt
                else {
                    continue;
                };
                if *actual == op {
                    match (op, altered) {
                        (_, Some(other)) => *actual = other,
                        (FiberOp::TryOffer, _) => args[1] = Operand::Const(Const::Bool(false)),
                        (FiberOp::Close, _) => *on_fail = Some(OnFail::Propagate),
                        _ => args.clear(),
                    }
                    found = true;
                }
            }
        }
        assert!(found, "source must exercise {op:?}");
        let saved = BackendInput::new(program).unwrap().to_json().unwrap();
        let errors = BackendInput::from_json(&saved)
            .and_then(|input| input.compile(&Options::default()))
            .unwrap_err();
        assert!(
            errors.iter().any(|e| e.kind == ErrorKind::InvalidFlowIr),
            "{op:?}: {errors:?}"
        );
    }
}

#[test]
fn blocked_immediate_calls_interrupt_background_and_resumed_tasks() {
    check(
        r#"
import Std.Queue.{Queue, QueueClosed}
import Std.Semaphore.{Semaphore}
import Std.Deferred.{Deferred}
import Std.Task
fn get() -> Int {
  with q = Queue[Int](capacity: 1) { q.take() escape { QueueClosed -> 0 } }
}
fn reserve() -> Int {
  with s = Semaphore(permits: 1) {
    with _held = s.Permits(n: 1) {
      with p = s.Permits(n: 1) { p.count() }
    }
  }
}
pub fn answer() -> Bool uses { Async } {
  with blocked = Deferred[Bool], reported = Deferred[Bool], trigger = Queue[Int](capacity: 1) {
    with tasks = Task.Group {
      tasks.start(|| {
        trigger.take() escape { QueueClosed -> 0 }
        get()
        blocked.complete(True)
        ()
      })
      turn = tasks.start(|| 1)
      turn.join()
      trigger.try_offer(42)
    }
    with bg = Task.Background(on_failure: |_| { reported.complete(True)
      () }) {
      bg.start(|| {
        get()
        blocked.complete(True)
        ()
      })
      bg.start(|| {
        reserve()
        blocked.complete(True)
        ()
      })
    }
    blocked.poll() == None && reported.poll() == None
  }
}
"#,
        true,
    );
}

#[test]
fn completed_handoffs_survive_cancellation_until_the_next_wait() {
    check(
        r#"
import Std.Queue.{Queue, QueueClosed}
import Std.Task
import Std.Deferred.{Deferred}
pub fn answer() -> Bool uses { Async } {
  with q = Queue[String](capacity: 1), never = Deferred[()], delivered = Deferred[String] {
    with tasks = Task.Group {
      tasks.start(|| {
        value = q.take() escape { QueueClosed -> "closed" }
        delivered.complete(value)
        never.await()
      })
      turn = tasks.start(|| 1)
      turn.join()
      q.try_offer("value#{7}")
    }
    q.size() == 0 && delivered.poll() == Some("value7")
  }
}
"#,
        true,
    );
}

#[test]
fn maximum_counts_fit_an_int_and_dequeued_storage_is_reusable() {
    check(
        r#"
import Std.Queue.{Queue}
import Std.Semaphore.{Semaphore}
fn rotate(q: use Queue[String], n: Int) -> Bool {
  if n == 0 { q.size() == 0 } else {
    if q.try_offer("item#{n}") && q.poll() == Some("item#{n}") {
      rotate(q, n - 1)
    } else { False }
  }
}
pub fn answer() -> Bool {
  with q = Queue[String](capacity: 2147483647), s = Semaphore(permits: 2147483647) {
    held = with p = s.Permits(n: 2147483647) {
      p.count() == 2147483647 && s.available() == 0
    }
    held && s.available() == 2147483647 && rotate(q, 1024)
  }
}
"#,
        false,
    );
}

#[test]
fn a_nonblocking_queue_helper_can_be_called_from_immediate_code_and_tasks() {
    check(
        r#"
import Std.Queue.{Queue}
import Std.Task
fn count(q: use Queue[Int]) -> Int { q.size() }
fn once() -> Int {
  with q = Queue[Int](capacity: 1) {
    q.try_offer(42)
    count(q)
  }
}
pub fn answer() -> Bool uses { Async } {
  with q = Queue[Int](capacity: 1), tasks = Task.Group {
    child = tasks.start(|| count(q))
    once() == 1 && child.join() == 0
  }
}
"#,
        true,
    );
}
