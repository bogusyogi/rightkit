//! Synthetic logins for import, speed and memory journeys. Every title, user name, address and password is made at run
//! time from a seed. The addresses use the reserved `.invalid` domain, so no login can point at a real site.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const PASSWORD_LEN: usize = 24;
const ALPHABET: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// No `Debug`: a synthetic password must not be printed by a failure message.
pub struct SyntheticLogin {
    pub title: String,
    pub username: String,
    pub url: String,
    pub password: String,
}

/// A seed from the clock. Odd, so the generator state never starts at zero.
pub fn fresh_seed() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1, |d| d.as_nanos() as u64);
    nanos | 1
}

fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn password(state: &mut u64) -> String {
    (0..PASSWORD_LEN)
        .map(|_| {
            let index = (next(state) % ALPHABET.len() as u64) as usize;
            // Always in range: the index is taken modulo the alphabet's length.
            char::from(ALPHABET.get(index).copied().unwrap_or(b'a'))
        })
        .collect()
}

/// `count` logins, numbered from zero, each with its own password drawn from `seed`.
pub fn synthetic_logins(count: usize, seed: u64) -> impl Iterator<Item = SyntheticLogin> {
    let mut state = seed;
    (0..count).map(move |n| SyntheticLogin {
        title: format!("Synthetic site {n:05}"),
        username: format!("tester-{n:05}"),
        url: format!("https://site-{n:05}.invalid"),
        password: password(&mut state),
    })
}

/// One CSV field, quoted when it holds a comma, a quote or a line break.
fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// Writes the header and `logins` in the columns of a Chrome password export: name, url, username, password and an empty
/// note. The file holds every password in plain text: remove it with [`remove_if_present`] as soon as it was read.
pub fn write_chrome_csv(
    path: &Path,
    logins: impl IntoIterator<Item = SyntheticLogin>,
) -> Result<(), String> {
    let mut text = String::from("name,url,username,password,note\n");
    for login in logins {
        let row = [
            login.title,
            login.url,
            login.username,
            login.password,
            String::new(),
        ];
        let line: Vec<String> = row.iter().map(|field| csv_field(field)).collect();
        text.push_str(&line.join(","));
        text.push('\n');
    }
    std::fs::write(path, text).map_err(|error| format!("write the import file: {error}"))
}

/// Deletes a fixture file. A file that is already gone is not an error; any other failure is.
pub fn remove_if_present(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("delete the import file: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn the_synthetic_set_holds_ten_thousand_distinct_logins_with_reserved_addresses() {
        const COUNT: usize = 10_000;
        let logins: Vec<SyntheticLogin> = synthetic_logins(COUNT, fresh_seed()).collect();
        assert_eq!(logins.len(), COUNT, "the synthetic set size");

        let titles: HashSet<&str> = logins.iter().map(|login| login.title.as_str()).collect();
        assert_eq!(titles.len(), COUNT, "every title is distinct");

        let passwords: HashSet<&str> = logins.iter().map(|login| login.password.as_str()).collect();
        assert_eq!(passwords.len(), COUNT, "every password is distinct");

        assert!(
            logins
                .iter()
                .all(|login| login.url.ends_with(".invalid")
                    && login.username.starts_with("tester-")),
            "every address uses the reserved .invalid domain"
        );
    }

    #[test]
    fn the_csv_has_the_export_columns_and_is_removed_once() {
        let path =
            std::env::temp_dir().join(format!("rightkit-fixtures-{}.csv", std::process::id()));
        let login = SyntheticLogin {
            title: "a, \"b\"".to_owned(),
            username: "u".to_owned(),
            url: "https://x.invalid".to_owned(),
            password: "p".to_owned(),
        };
        write_chrome_csv(&path, [login]).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "name,url,username,password,note\n\"a, \"\"b\"\"\",https://x.invalid,u,p,\n"
        );
        remove_if_present(&path).unwrap();
        assert!(!path.exists());
        remove_if_present(&path).unwrap();
    }
}
