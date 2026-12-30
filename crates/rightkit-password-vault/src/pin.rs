//! PINs: uniform digits, drawing again when the result is one of the first an attacker would try.

use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::generator::pick;
use crate::secret::SecretString;

/// A PIN of 4 to 12 digits that is not all one digit, a straight run, one block repeated, or (of four) a recent year.
pub fn generate_pin(length: usize) -> Result<SecretString> {
    if !(4..=12).contains(&length) {
        return Err(Error::Invalid {
            what: "PIN options",
            reason: "length must be 4 to 12",
        });
    }
    loop {
        let mut digits = Zeroizing::new(Vec::with_capacity(length));
        for _ in 0..length {
            digits.push(pick(b"0123456789")?);
        }
        if !guessable(&digits) {
            return Ok(SecretString::new(
                digits.iter().map(|d| char::from(*d)).collect(),
            ));
        }
    }
}

fn guessable(digits: &[u8]) -> bool {
    let step = |by: u8| {
        digits
            .windows(2)
            .all(|w| matches!(w, [a, b] if (a - b'0' + by) % 10 == b - b'0'))
    };
    let repeats = (1..=digits.len() / 2).any(|size| {
        digits.len().is_multiple_of(size)
            && digits.chunks(size).all(|c| Some(c) == digits.get(..size))
    });
    let year = digits.len() == 4 && (digits.starts_with(b"19") || digits.starts_with(b"20"));
    step(1) || step(9) || repeats || year
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_obvious_pins_are_drawn_again() {
        for bad in [
            "0000", "1234", "7890", "9876", "1212", "123123", "1987", "2026",
        ] {
            assert!(guessable(bad.as_bytes()), "{bad}");
        }
        for fine in ["2580", "7305", "112233", "49027"] {
            assert!(!guessable(fine.as_bytes()), "{fine}");
        }
    }

    #[test]
    fn a_pin_has_the_length_asked_and_only_digits() -> Result<()> {
        for length in [4, 6, 12] {
            let pin = generate_pin(length)?;
            assert_eq!(pin.expose().len(), length);
            assert!(pin.expose().bytes().all(|b| b.is_ascii_digit()));
        }
        assert!(generate_pin(3).is_err());
        assert!(generate_pin(13).is_err());
        Ok(())
    }
}
