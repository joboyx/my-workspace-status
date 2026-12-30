//! Legacy name of `myws`, kept for people and installed copies that still
//! start `ws`: `ws --update` sees a new install only when its own file changes.

fn main() -> std::process::ExitCode {
    // stderr: stdout carries the `--json` snapshot.
    eprintln!("ws is now myws. ws still works for now; a later release removes it.");
    workspace_status::cli_main()
}
