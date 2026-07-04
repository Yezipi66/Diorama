//! HaremCore CLI — B0 engineering baseline.
//!
//! Thin shell: collect args, delegate to `haremcore_core::dispatch`, print the
//! result, and map errors to a non-zero exit code. All logic lives in the core
//! library so it can be unit-tested without spawning a process.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    match haremcore_core::dispatch(&args) {
        Ok(output) => {
            print!("{output}");
            if !output.ends_with('\n') {
                println!();
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(2)
        }
    }
}
