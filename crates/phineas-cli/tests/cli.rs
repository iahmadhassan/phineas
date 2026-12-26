//! Runs the real `phineas` binary and checks its output and exit codes.

use std::process::{Command, Output};

const SUBCOMMANDS: [&str; 3] = ["scan", "map", "ablate"];

fn phineas(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_phineas"))
        .args(args)
        .output()
        .expect("the phineas binary should start")
}

#[test]
fn stubs_fail_with_a_clear_message() {
    for name in SUBCOMMANDS {
        let output = phineas(&[name]);
        assert_eq!(output.status.code(), Some(1), "exit code of `{name}`");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            format!("error: `{name}` is not implemented yet\n"),
        );
        assert!(output.stdout.is_empty(), "stdout of `{name}`");
    }
}

#[test]
fn help_lists_every_subcommand_as_unimplemented() {
    let output = phineas(&["--help"]);
    assert_eq!(output.status.code(), Some(0));
    let help = String::from_utf8_lossy(&output.stdout);
    for name in SUBCOMMANDS {
        let line = help
            .lines()
            .find(|line| line.trim_start().starts_with(name))
            .unwrap_or_else(|| panic!("`{name}` missing from help:\n{help}"));
        assert!(line.contains("not implemented yet"), "{line}");
    }
}

#[test]
fn usage_errors_exit_with_code_2() {
    for args in [&[][..], &["no-such-command"], &["scan", "--no-such-flag"]] {
        let output = phineas(args);
        assert_eq!(output.status.code(), Some(2), "exit code of {args:?}");
        assert!(!output.stderr.is_empty(), "stderr of {args:?}");
    }
}
