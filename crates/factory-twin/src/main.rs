//! `shado-twin mcp [--site FILE]` connects Claude to a site.
//! `shado-twin call METHOD [JSON] --site FILE` makes one request, for scripts.

use std::path::PathBuf;
use std::process::ExitCode;

use factory_twin::{Store, mcp};
use serde_json::{Value, json};

const USAGE: &str = "Usage:
  shado-twin mcp [--site FILE]                 connect Claude over standard input and output
  shado-twin call METHOD [JSON] [--site FILE]  make one request and print the answer

FILE keeps the site between calls. Point the API server at the same file with
SHADO_TWIN_FILE, and the dashboard and Claude work on the same site.";

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut site: Option<PathBuf> = None;
    if let Some(i) = args.iter().position(|a| a == "--site") {
        if i + 1 >= args.len() {
            return fail(USAGE);
        }
        site = Some(PathBuf::from(args.remove(i + 1)));
        args.remove(i);
    }
    let mut store = Store::new(site);
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["mcp"] => {
            let stdin = std::io::stdin().lock();
            match mcp::serve(stdin, std::io::stdout().lock(), &mut store) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => fail(&e.to_string()),
            }
        }
        ["call", method] => call(&mut store, method, json!({})),
        ["call", method, params] => match serde_json::from_str(params) {
            Ok(params) => call(&mut store, method, params),
            Err(e) => fail(&format!("The request is not JSON: {e}")),
        },
        _ => fail(USAGE),
    }
}

fn call(store: &mut Store, method: &str, params: Value) -> ExitCode {
    match store.call(method, params) {
        Ok(Value::String(text)) => println!("{text}"),
        Ok(other) => println!("{other}"),
        Err(e) => return fail(&e.to_string()),
    }
    ExitCode::SUCCESS
}

fn fail(why: &str) -> ExitCode {
    eprintln!("{why}");
    ExitCode::FAILURE
}
