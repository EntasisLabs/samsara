use rust_ci_engine::{CiResult, contract::*, validation::*};
fn load<T: serde::de::DeserializeOwned>(path: &str) -> CiResult<T> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{path}: {e}"))
}
fn cli(args: &[String]) -> CiResult<()> {
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["validate", path] => {
            let request: RunRequest = load(path)?;
            validate_request(&request)?;
            println!("contract v1 structurally valid; Grapheme compilation and execution NOT validated");
            Ok(())
        }
        ["submit", path] => {
            let request: RunRequest = load(path)?;
            validate_request(&request)?;
            Err("execution not implemented: no source materialization, Grapheme host or durable Stasis consumer; nothing submitted".into())
        }
        ["inspect", request_path, result_path] => {
            let request: RunRequest = load(request_path)?;
            let result: RunResult = load(result_path)?;
            validate_result(&result, &request)?;
            println!("{}", serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?);
            // Inspection is not attestation: this is an offline, caller-supplied record.
            Ok(())
        }
        _ => Err("usage: rust-ci-engine validate REQUEST.json | submit REQUEST.json | inspect REQUEST.json RESULT.json (offline record only)".into()),
    }
}
fn main() {
    if let Err(e) = cli(&std::env::args().skip(1).collect::<Vec<_>>()) {
        eprintln!("{e}");
        std::process::exit(2);
    }
}
