use std::ffi::OsString;

use hecate_seance::widget::Program;

use super::*;

fn env(shell: &str) -> Vec<(OsString, OsString)> {
    vec![
        ("SHELL".into(), "/bin/false".into()),
        ("SHELL".into(), shell.into()),
    ]
}

/// What nushell is told to run, of a tab that starts a shell.
fn script(marks: bool) -> String {
    let nu = "/run/current-system/sw/bin/nu";
    match set_up(Program::Shell, &env(nu), marks) {
        Program::Command { program, args } => {
            assert_eq!(program, nu);
            assert_eq!(args[0], "-e");
            assert_eq!(args.len(), 2);
            args[1].clone().into_string().unwrap()
        }
        Program::Shell => panic!("nushell was not set up"),
    }
}

#[test]
fn nushell_is_told_to_mark_its_commands() {
    let on = script(true);
    assert!(on.contains("shell_integration.osc133 = true"), "{on}");
    assert!(on.contains("cmdline_url="), "{on}");
}

#[test]
fn with_marks_off_nushell_still_says_its_folder() {
    let off = script(false);
    assert!(off.contains("shell_integration.osc133 = false"), "{off}");
    assert!(off.contains("shell_integration.osc7 = true"), "{off}");
    assert!(!off.contains("cmdline_url="), "{off}");
}

#[test]
fn another_shell_and_a_command_start_as_they_are() {
    for shell in ["/bin/bash", "/usr/bin/fish", "/opt/nushell-wrapper", ""] {
        assert!(matches!(
            set_up(Program::Shell, &env(shell), true),
            Program::Shell
        ));
    }
    let command = Program::Command {
        program: "nu".into(),
        args: vec!["script.nu".into()],
    };
    match set_up(command, &env("/usr/bin/nu"), true) {
        Program::Command { args, .. } => assert_eq!(args, ["script.nu"]),
        Program::Shell => panic!("a command became a shell"),
    }
}
