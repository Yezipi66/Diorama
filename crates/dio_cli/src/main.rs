//! Diorama CLI — the process shell.
//!
//! Thin shell: collect args, delegate to `dio_app::dispatch`, print the result,
//! and map errors to a non-zero exit code. All logic lives in libraries so it
//! can be tested without spawning a process.
//!
//! Dispatch moved from `dio_core` to `dio_app` because `dio_llm` depends on
//! `dio_core`, so `dio_core` can never reach the write gate. `dio_app` sits
//! above both and delegates every command it does not add, so the existing
//! surface is unchanged.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // `chat` is the one command that reads while it runs, so it cannot go
    // through `dispatch`: that returns one finished string, which is a shape a
    // loop does not have. Everything else is unchanged.
    if args.first().map(String::as_str) == Some("chat") {
        return chat(&args[1..]);
    }

    match dio_app::dispatch(&args) {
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

/// Hold a conversation on the process's own stdin and stdout.
///
/// The only place in the workspace that names them. `run_chat` takes both, so
/// a whole conversation can be played through it in a test without a terminal.
fn chat(args: &[String]) -> ExitCode {
    let parsed = match dio_app::ChatArgs::parse(args) {
        Ok(parsed) => parsed,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };

    // The same two ambient sources the interface runs with: `env.conf` first,
    // then the process environment. Reading only the environment here is what
    // made the terminal and the window disagree about which gateway a role
    // points at — the file was written by the settings page and read by nobody
    // on this side of it.
    let settings = dio_app::Settings::from_files();

    // The owner's prompt rewrites, read once for this conversation. A rewrite
    // saved while a conversation runs takes effect at the next one; the
    // settings page says so. Only the issues that make a prompt silently stop
    // doing its job are announced here — see `install_from_default_dir`.
    for note in dio_app::prompt_templates::install_from_default_dir() {
        println!("@note {note}");
    }

    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();

    // Two questions, asked in this order, and both have to be yes.
    //
    // 1. Was this built with `rich-input`? If not there is no terminal library
    //    linked and nothing to choose between.
    // 2. Is stdin actually a terminal? `diorama chat < script.txt` and
    //    `echo hi | diorama chat` both reach here in a `rich-input` build, and
    //    line editing on a pipe is at best noise and at worst a hang. This is
    //    also what keeps the two builds identical everywhere it is possible for
    //    them to be identical.
    //
    // The fallback is silent because there is nothing to report: reading bytes
    // is not a degraded mode, it is what the other command does.
    #[cfg(feature = "rich-input")]
    {
        use std::io::IsTerminal;
        if stdin.is_terminal() {
            let source = dio_app::RichLines::new();
            match source {
                Ok(mut source) => {
                    return match dio_app::run_chat_source(
                        &settings,
                        &parsed,
                        &mut source,
                        &mut stdout,
                    ) {
                        Ok(_) => ExitCode::SUCCESS,
                        Err(err) => {
                            eprintln!("error: {err}");
                            ExitCode::from(2)
                        }
                    };
                }
                // The terminal said it was a terminal and then refused to be
                // taken. Say so — unlike the case above, something did go
                // wrong — and carry on reading bytes rather than refusing to
                // hold the conversation at all.
                Err(err) => {
                    eprintln!("note: no line editing ({err}); reading plain input");
                }
            }
        }
    }

    match dio_app::run_chat(&settings, &parsed, stdin.lock(), &mut stdout) {
        Ok(_) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(2)
        }
    }
}
