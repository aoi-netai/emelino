//! Source syntax, standard-library and editor regressions for Emela v0.29.1.
mod support;
use emelino_cli::frontend::{Source, analyze_sources};
use emelino_compiler::Options;

#[test]
fn local_capture_loop_and_match_and_escape_guards() {
    let output = support::compile(
        r#"
error Small(value: Int)
fn check(n: Int) -> Int fails Small {
  if n < 42 { fail Small(n) }
  n
}
pub fn answer() -> Int {
  stride = 2
  fn advance(n: Int) -> Int { n + stride }
  value = loop accumulate(i: 0, sum: 0) {
    i match {
      x where x < 20 -> accumulate(x + 1, advance(sum))
      _ -> sum
    }
  }
  check(value) escape {
    Small(n) where n == 40 -> advance(n)
    Small(_) -> 0
  }
}
"#,
        &[("answer", "answer")],
        &Options::default(),
    );
    support::compile_and_run(
        &output,
        r#"
#include "emela_embedded.h"
#include "emela_board.h"
#include <stdlib.h>
_Noreturn void emela_board_defect(EmelaDefectKind k,const char *text,uint16_t n) {
  (void)k; (void)text; (void)n; abort();
}
int main(void) { return answer() == 42 ? 0 : 1; }
"#,
    );
}

#[test]
fn derived_json_codec_round_trips_a_renamed_field() {
    let output = support::compile(
        r#"
import Std.Dynamic.{Encode, Decode}
import Std.Json
type Reading(@key("sensorId") id: Int, value: String) derive Eq, Encode, Decode
pub fn answer() -> Bool {
  data = Reading(id: 42, value: "hello")
  text = Json.encode(data)
  back: Reading = Json.decode(text) escape { _ -> panic("decode") }
  data == back && String.contains(text, "sensorId")
}
"#,
        &[("answer", "answer")],
        &Options::default()
            .with_heap_bytes(65536)
            .with_string_capacity(512),
    );
    support::compile_and_run(
        &output,
        r#"
#include "emela_embedded.h"
#include "emela_board.h"
#include <stdlib.h>
_Noreturn void emela_board_defect(EmelaDefectKind k,const char *text,uint16_t n) {
  (void)k; (void)text; (void)n; abort();
}
int main(void) {
  for (unsigned i = 0; i < 64; ++i) if(!answer()) return 1;
  return 0;
}
"#,
    );
}

#[test]
fn reserved_identifiers_and_deprecated_effect_expressions_are_warnings() {
    let source = Source {
        name: "main.emel",
        text: r#"
effect Value { fn get() -> Int }
handler Answer: Value { fn get() { 42 } }
pub fn answer() -> Int {
  with Answer {
    finally = (use Value).get()
    finally
  }
}
"#,
    };
    let analysis = analyze_sources(&[source], "main.emel").unwrap();
    analysis
        .require_valid(std::path::Path::new("main.emel"))
        .unwrap();
    for code in ["W1001", "W4401"] {
        assert!(
            analysis
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code.as_deref() == Some(code)
                    && !diagnostic.error
                    && diagnostic.range.is_some()),
            "{:?}",
            analysis.diagnostics
        );
    }
}
