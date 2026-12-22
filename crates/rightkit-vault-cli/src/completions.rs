//! Shell completion scripts for bash, zsh, fish and PowerShell, built from a small static
//! description of the program's top-level commands.

/// A shell that can load completions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
    PowerShell,
}

/// One top-level command: its name and a one-line summary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    pub name: &'static str,
    pub summary: &'static str,
}

/// Returns the completion script for `program`, offering `commands` as its first word.
///
/// The program name must be non-empty and use only ASCII letters, digits, `_` and `-`;
/// otherwise the result is an empty string. Command names outside that set are left out.
/// Summaries lose control characters and quote characters, so they cannot end a quoted
/// string in the script.
pub fn completions(shell: Shell, program: &str, commands: &[Command]) -> String {
    if !is_word(program) {
        return String::new();
    }
    let names: Vec<(&str, String)> = commands
        .iter()
        .filter(|command| is_word(command.name))
        .map(|command| (command.name, sanitize(command.summary)))
        .collect();
    let function = program.replace('-', "_");
    match shell {
        Shell::Bash => bash(program, &function, &names),
        Shell::Zsh => zsh(program, &function, &names),
        Shell::Fish => fish(program, &names),
        Shell::PowerShell => powershell(program, &names),
    }
}

fn is_word(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn sanitize(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !"'\"`$\\".contains(*c))
        .collect()
}

fn bash(program: &str, function: &str, names: &[(&str, String)]) -> String {
    let words: Vec<&str> = names.iter().map(|(name, _)| *name).collect();
    format!(
        "_{function}_complete() {{\n  if [ \"$COMP_CWORD\" -eq 1 ]; then\n    COMPREPLY=( $(compgen -W '{}' -- \"${{COMP_WORDS[COMP_CWORD]}}\") )\n  fi\n}}\ncomplete -F _{function}_complete {program}\n",
        words.join(" ")
    )
}

fn zsh(program: &str, function: &str, names: &[(&str, String)]) -> String {
    let mut entries = String::new();
    for (name, summary) in names {
        entries.push_str(&format!("    '{name}:{summary}'\n"));
    }
    format!(
        "#compdef {program}\n_{function}() {{\n  local -a commands\n  commands=(\n{entries}  )\n  _describe -t commands 'command' commands\n}}\ncompdef _{function} {program}\n"
    )
}

fn fish(program: &str, names: &[(&str, String)]) -> String {
    let mut script = String::new();
    for (name, summary) in names {
        script.push_str(&format!(
            "complete -c {program} -n __fish_use_subcommand -a {name} -d '{summary}'\n"
        ));
    }
    script
}

fn powershell(program: &str, names: &[(&str, String)]) -> String {
    let mut items = String::new();
    for (name, summary) in names {
        items.push_str(&format!(
            "        [pscustomobject]@{{ Name = '{name}'; Summary = '{summary}' }}\n"
        ));
    }
    format!(
        "Register-ArgumentCompleter -Native -CommandName '{program}' -ScriptBlock {{\n    param($wordToComplete, $commandAst, $cursorPosition)\n    $commands = @(\n{items}    )\n    $commands | Where-Object {{ $_.Name -like \"$wordToComplete*\" }} | ForEach-Object {{\n        [System.Management.Automation.CompletionResult]::new($_.Name, $_.Name, 'ParameterValue', $_.Summary)\n    }}\n}}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMANDS: [Command; 2] = [
        Command {
            name: "read",
            summary: "print one field",
        },
        Command {
            name: "run",
            summary: "it's run with args",
        },
    ];

    #[test]
    fn bash_offers_command_names() {
        let script = completions(Shell::Bash, "example-cli", &COMMANDS);
        assert!(script.contains("compgen -W 'read run'"));
        assert!(script.contains("complete -F _example_cli_complete example-cli"));
    }

    #[test]
    fn zsh_lists_commands_with_summaries() {
        let script = completions(Shell::Zsh, "example", &COMMANDS);
        assert!(script.starts_with("#compdef example\n"));
        assert!(script.contains("    'read:print one field'\n"));
        assert!(script.contains("compdef _example example"));
    }

    #[test]
    fn fish_and_powershell_use_sanitized_summaries() {
        let fish = completions(Shell::Fish, "example", &COMMANDS);
        assert!(fish.contains("-a run -d 'its run with args'"));
        let shell = completions(Shell::PowerShell, "example", &COMMANDS);
        assert!(shell.contains("Name = 'read'; Summary = 'print one field'"));
        assert!(shell.contains("-CommandName 'example'"));
    }

    #[test]
    fn invalid_program_name_gives_empty_script() {
        assert_eq!(completions(Shell::Bash, "bad name", &COMMANDS), "");
        assert_eq!(completions(Shell::Zsh, "", &COMMANDS), "");
        assert_eq!(completions(Shell::Fish, "a';rm", &COMMANDS), "");
    }

    #[test]
    fn invalid_command_names_are_left_out() {
        let commands = [Command {
            name: "bad name",
            summary: "x",
        }];
        let script = completions(Shell::Bash, "example", &commands);
        assert!(script.contains("compgen -W ''"));
    }
}
