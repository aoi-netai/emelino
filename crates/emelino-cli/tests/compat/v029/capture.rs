//! Built as an example of emelino-cli at the last v0.27.0 revision by regenerate.py.
#[path = "../tests/support/migrate.rs"]
mod migrate;
use emelino_cli::{frontend, upstream_adapter};
use std::path::Path;

fn main() {
    for path in std::env::args().skip(1) {
        let contents = std::fs::read_to_string(&path).unwrap();
        let source = migrate::source(&contents);
        let flow = frontend::generate(&source, Path::new("main.emel"))
            .unwrap()
            .module;
        let mut program = upstream_adapter::adapt(&flow, &[]).unwrap();
        for ((_, func), (_, raw)) in program.functions.iter_mut().zip(flow.functions.iter()) {
            func.exported = raw.exported;
        }
        println!("{}", serde_json::to_string(&(&source, &program)).unwrap());
    }
}
