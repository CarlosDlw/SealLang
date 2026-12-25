//! Shell completions and the manual page.
//!
//! Completions are generated from the exact clap command tree used by the
//! parser. The default output is a dynamic hook: the shell asks the installed
//! `seal` binary for candidates, so commands, subcommands, positions, flags,
//! aliases, enum values, and project-specific names stay in sync with the
//! running tool. `--static` emits a standalone clap-complete script for
//! environments that cannot invoke the binary during completion.

use std::path::Path;
use std::process::ExitCode;

use clap::Command;
use clap_complete::env::{
    Bash as BashEnv, Elvish as ElvishEnv, EnvCompleter as _, Fish as FishEnv,
    Powershell as PowershellEnv, Zsh as ZshEnv,
};

use crate::cli::{CompletionsArgs, ManArgs, Shell};
use crate::ui;

pub(crate) fn completions(args: &CompletionsArgs) -> ExitCode {
    let command = crate::cli::command();
    let script = if args.r#static {
        static_script(args.shell, command)
    } else {
        match registration(args.shell) {
            Ok(script) => script,
            Err(error) => {
                return ui::error(
                    "E8111",
                    &format!(
                        "cannot generate {} completions: {error}",
                        shell_name(args.shell)
                    ),
                );
            }
        }
    };
    write(args.output.as_deref(), &script)
}

pub(crate) fn man(args: &ManArgs) -> ExitCode {
    write(args.output.as_deref(), &manual(&crate::cli::command()))
}

fn write(path: Option<&Path>, text: &str) -> ExitCode {
    let Some(path) = path else {
        use std::io::Write as _;
        return match std::io::stdout().write_all(text.as_bytes()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
            Err(error) => ui::error("E8111", &format!("cannot write output: {error}")),
        };
    };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        return ui::error(
            "E8111",
            &format!("cannot create `{}`: {error}", parent.display()),
        );
    }
    match std::fs::write(path, text) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => ui::error(
            "E8111",
            &format!("cannot write `{}`: {error}", path.display()),
        ),
    }
}

fn shell_name(shell: Shell) -> &'static str {
    match shell {
        Shell::Bash => "bash",
        Shell::Zsh => "zsh",
        Shell::Fish => "fish",
        Shell::Elvish => "elvish",
        Shell::Powershell => "powershell",
    }
}

fn registration(shell: Shell) -> Result<String, std::io::Error> {
    let mut buffer = Vec::new();
    match shell {
        Shell::Bash => {
            BashEnv.write_registration("COMPLETE", "seal", "seal", "seal", &mut buffer)?
        }
        Shell::Zsh => ZshEnv.write_registration("COMPLETE", "seal", "seal", "seal", &mut buffer)?,
        Shell::Fish => {
            FishEnv.write_registration("COMPLETE", "seal", "seal", "seal", &mut buffer)?
        }
        Shell::Elvish => {
            ElvishEnv.write_registration("COMPLETE", "seal", "seal", "seal", &mut buffer)?
        }
        Shell::Powershell => {
            PowershellEnv.write_registration("COMPLETE", "seal", "seal", "seal", &mut buffer)?
        }
    }
    String::from_utf8(buffer)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

fn static_script(shell: Shell, mut command: Command) -> String {
    let mut buffer = Vec::new();
    let shell = match shell {
        Shell::Bash => clap_complete::aot::Shell::Bash,
        Shell::Zsh => clap_complete::aot::Shell::Zsh,
        Shell::Fish => clap_complete::aot::Shell::Fish,
        Shell::Elvish => clap_complete::aot::Shell::Elvish,
        Shell::Powershell => clap_complete::aot::Shell::PowerShell,
    };
    clap_complete::aot::generate(shell, &mut command, "seal", &mut buffer);
    String::from_utf8_lossy(&buffer).into_owned()
}

fn manual(command: &Command) -> String {
    let mut text = String::new();
    text.push_str(".TH SEAL 1 \"\" \"seal ");
    text.push_str(env!("CARGO_PKG_VERSION"));
    text.push_str("\" \"User Commands\"\n");
    text.push_str(".SH NAME\nseal \\- the Seal project tool\n");
    text.push_str(".SH SYNOPSIS\n.B seal\n[OPTIONS] <COMMAND> [ARGS]\n");
    text.push_str(".SH DESCRIPTION\n");
    text.push_str(&roff(&about(command)));
    text.push_str("\n.SH COMMANDS\n");
    for subcommand in command.get_subcommands() {
        if subcommand.is_hide_set() {
            continue;
        }
        text.push_str(".TP\n.B ");
        text.push_str(&roff(subcommand.get_name()));
        text.push('\n');
        text.push_str(&roff(&about(subcommand)));
        text.push('\n');
    }
    text.push_str(".SH OPTIONS\n");
    for argument in command.get_arguments() {
        let Some(long) = argument.get_long() else {
            continue;
        };
        text.push_str(".TP\n.B \\-\\-");
        text.push_str(&roff(long));
        text.push('\n');
        let help = argument
            .get_help()
            .map(ToString::to_string)
            .unwrap_or_default();
        text.push_str(&roff(&help));
        text.push('\n');
    }
    text.push_str(".SH FILES\n");
    text.push_str("\\fIseal.toml\\fR project manifest, \\fIseal.lock\\fR lockfile.\n");
    text
}

fn about(command: &Command) -> String {
    command
        .get_about()
        .map(ToString::to_string)
        .unwrap_or_default()
}

fn roff(text: &str) -> String {
    let mut escaped = text.replace('\\', "\\\\");
    escaped = escaped.replace('-', "\\-");
    if escaped.starts_with('.') || escaped.starts_with('\'') {
        escaped.insert_str(0, "\\&");
    }
    escaped
}
