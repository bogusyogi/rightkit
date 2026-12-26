//! Finding a known program in the CSV listing of `tasklist /FO CSV /NH`, and on Windows the
//! rule for a program that competes for the same input: stand down, ask once or override.

/// The title of the first listed process whose image name starts with a `known` lowercase
/// prefix; `known` pairs that prefix with the title.
pub fn first_listed<'a>(listing: &str, known: &[(&str, &'a str)]) -> Option<&'a str> {
    listing.lines().find_map(|line| {
        let name = line
            .trim()
            .trim_start_matches('"')
            .split('"')
            .next()?
            .to_lowercase();
        known
            .iter()
            .find(|(prefix, _)| name.starts_with(prefix))
            .map(|(_, title)| *title)
    })
}

/// The programs known to use the middle mouse button, for [`first_listed`].
pub const MIDDLE_BUTTON_PROGRAMS: &[(&str, &str)] = &[
    ("logioptionsplus", "Logitech Options+"),
    ("xmousebuttoncontrol", "X-Mouse Button Control"),
    ("autohotkey", "AutoHotkey"),
];

/// The running program that competes for the middle mouse button.
#[cfg(windows)]
pub static MIDDLE_BUTTON: Contender = Contender::new(MIDDLE_BUTTON_PROGRAMS);

/// What the user decided about a competing program.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contest {
    StandDown,
    Ask,
    Override,
}

#[cfg(windows)]
impl Contest {
    /// The stored decision: `standDown`, `ask`; anything else overrides.
    pub fn of_setting(stored: &str) -> Self {
        match stored {
            "standDown" => Contest::StandDown,
            "ask" => Contest::Ask,
            _ => Contest::Override,
        }
    }

    /// Whether a feature that is switched on is still wanted under the stored decision.
    pub fn wanted(feature_on: bool, stored: &str) -> bool {
        feature_on && Self::of_setting(stored) != Contest::StandDown
    }

    /// The value to store for the person's answer to the question.
    pub fn answer_setting(keep: bool) -> &'static str {
        if keep { "override" } else { "standDown" }
    }
}

/// A running program from a known list that competes for an input, looked for once per process.
#[cfg(windows)]
pub struct Contender {
    known: &'static [(&'static str, &'static str)],
    holder: std::sync::OnceLock<Option<&'static str>>,
    asked: std::sync::atomic::AtomicBool,
}

#[cfg(windows)]
impl Contender {
    /// `known` as for [`first_listed`].
    pub const fn new(known: &'static [(&'static str, &'static str)]) -> Self {
        Self {
            known,
            holder: std::sync::OnceLock::new(),
            asked: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn holder(&self) -> Option<&'static str> {
        *self.holder.get_or_init(|| {
            let options =
                rightkit_child_process::RunOptions::new(std::time::Duration::from_secs(10))
                    .stdout_cap(4 * 1024 * 1024)
                    .stderr_cap(0);
            let output =
                rightkit_child_process::run("tasklist.exe", ["/FO", "CSV", "/NH"], &options)
                    .ok()
                    .filter(|output| !output.timed_out)?;
            first_listed(&String::from_utf8_lossy(&output.stdout.bytes), self.known)
        })
    }

    /// Whether the feature may take the input now. With [`Contest::Ask`] and a competing program
    /// running, the first call hands its title to `ask` and answers no; later calls answer yes.
    pub fn allows(&self, decided: Contest, ask: impl FnOnce(&'static str)) -> bool {
        match decided {
            Contest::StandDown => false,
            Contest::Override => true,
            Contest::Ask => {
                let Some(name) = self.holder() else {
                    return true;
                };
                if !self.asked.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    ask(name);
                    return false;
                }
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_middle_button_program_is_named_from_its_image() {
        assert_eq!(
            first_listed("\"AutoHotkey64.exe\",\"8\"", MIDDLE_BUTTON_PROGRAMS),
            Some("AutoHotkey")
        );
    }

    #[test]
    fn the_first_known_process_in_the_listing_wins() {
        let known = [("beta", "Beta"), ("alpha", "Alpha")];
        let listing = "\"System\",\"4\"\r\n\"Alpha64.exe\",\"8\"\r\n\"beta.exe\",\"9\"\r\n";
        assert_eq!(first_listed(listing, &known), Some("Alpha"));
        assert_eq!(first_listed("\"other.exe\",\"1\"", &known), None);
    }
}
