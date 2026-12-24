//! The command line over an account sign-in kept on this computer: `sign-in`, `carry <device>`
//! (or `carry --to <device>`), `status` and `forget`. The host words every refusal.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountCommand<'a> {
    Help,
    SignIn,
    /// Carry the sign-in to the computer of this name or device id.
    Carry(&'a str),
    Status,
    Forget,
}

/// Why the command line was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadAccount<'a> {
    /// `carry` without exactly one computer.
    CarryTarget,
    /// This command takes no arguments.
    Arguments(&'a str),
    Unknown(&'a str),
}

impl<'a> AccountCommand<'a> {
    pub fn parse(arguments: &'a [String]) -> Result<Self, BadAccount<'a>> {
        let Some((command, rest)) = arguments.split_first() else {
            return Ok(Self::Help);
        };
        if matches!(command.as_str(), "help" | "--help" | "-h") {
            return Ok(Self::Help);
        }
        if command == "carry" {
            let rest: Vec<&'a str> = rest.iter().map(String::as_str).collect();
            return match rest.as_slice() {
                [device] | ["--to", device] if !device.is_empty() => Ok(Self::Carry(device)),
                _ => Err(BadAccount::CarryTarget),
            };
        }
        if !rest.is_empty() {
            return Err(BadAccount::Arguments(command));
        }
        match command.as_str() {
            "sign-in" => Ok(Self::SignIn),
            "status" => Ok(Self::Status),
            "forget" => Ok(Self::Forget),
            _ => Err(BadAccount::Unknown(command)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn carry_takes_one_computer_bare_or_after_to() {
        for line in ["carry box", "carry --to box"] {
            assert_eq!(
                AccountCommand::parse(&words(line)),
                Ok(AccountCommand::Carry("box")),
                "{line}"
            );
        }
        for line in ["carry", "carry a b", "carry --to a b"] {
            assert_eq!(
                AccountCommand::parse(&words(line)),
                Err(BadAccount::CarryTarget),
                "{line}"
            );
        }
    }

    #[test]
    fn extra_words_are_refused_before_the_command_is_judged() {
        assert_eq!(
            AccountCommand::parse(&words("nothing here")),
            Err(BadAccount::Arguments("nothing"))
        );
        assert_eq!(
            AccountCommand::parse(&words("nothing")),
            Err(BadAccount::Unknown("nothing"))
        );
        assert_eq!(AccountCommand::parse(&[]), Ok(AccountCommand::Help));
        assert_eq!(
            AccountCommand::parse(&words("status")),
            Ok(AccountCommand::Status)
        );
    }
}
