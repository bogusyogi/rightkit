//! Bounded value types. Each prints a fixed placeholder under `Debug`, never its value.

use crate::LedgerError;
use serde::{Deserialize, Serialize};

macro_rules! redacted_debug {
    ($name:ident) => {
        impl ::std::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(concat!(stringify!($name), "(..)"))
            }
        }
    };
}
pub(crate) use redacted_debug;

/// Longest id, in bytes.
pub const MAX_ID_BYTES: usize = 96;
/// Longest text, in bytes.
pub const MAX_TEXT_BYTES: usize = 400;
/// Largest decimal scale of a [`Quantity`].
pub const MAX_SCALE: u8 = 9;

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ID_BYTES
        && value.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b':' | b'-')
        })
}

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, LedgerError> {
                let value = value.into();
                if valid_id(&value) {
                    Ok(Self(value))
                } else {
                    Err(LedgerError::BadId)
                }
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = LedgerError;
            fn try_from(value: String) -> Result<Self, LedgerError> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> String {
                value.0
            }
        }

        redacted_debug!($name);
    };
}

id_type!(
    /// The namespace a record lives in (a person's own, a household's shared one).
    Namespace
);
id_type!(
    /// The subject person of a record or a read. Opaque; never a name.
    PersonId
);
id_type!(
    /// The connected source a record came from.
    SourceId
);
id_type!(
    /// The evidence a record rests on (a statement file, a message, an entry the person made).
    EvidenceId
);
id_type!(
    /// Who is acting, as the authenticated transport names them.
    ActorId
);
id_type!(
    /// The agent acting for the actor, if any.
    AgentId
);
id_type!(
    /// The purpose the host recorded for a read.
    Purpose
);
id_type!(
    /// The provider a source is reached through (a clinical source or a bank-data provider), as the host
    /// names it. Opaque; never a name or an address.
    ProviderId
);
id_type!(
    /// A reference to a secret held in the vault. Never the secret.
    VaultRef
);

/// A short free text: a label, a merchant, a payee, an instrument. 1 to 400 bytes, no control character.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Text(String);

impl Text {
    pub fn new(value: impl Into<String>) -> Result<Self, LedgerError> {
        let value = value.into();
        if value.is_empty() || value.len() > MAX_TEXT_BYTES || value.chars().any(char::is_control) {
            Err(LedgerError::BadText)
        } else {
            Ok(Self(value))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Text {
    type Error = LedgerError;
    fn try_from(value: String) -> Result<Self, LedgerError> {
        Self::new(value)
    }
}

impl From<Text> for String {
    fn from(value: Text) -> String {
        value.0
    }
}

redacted_debug!(Text);

/// A calendar date, `YYYY-MM-DD`. ISO order means string order is date order.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct IsoDate(String);

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) {
                29
            } else {
                28
            }
        }
    }
}

impl IsoDate {
    pub fn new(value: impl Into<String>) -> Result<Self, LedgerError> {
        let value = value.into();
        let bytes = value.as_bytes();
        let shaped = bytes.len() == 10
            && bytes[4] == b'-'
            && bytes[7] == b'-'
            && bytes
                .iter()
                .enumerate()
                .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit());
        if !shaped {
            return Err(LedgerError::BadDate);
        }
        let year: u32 = value[0..4].parse().map_err(|_| LedgerError::BadDate)?;
        let month: u32 = value[5..7].parse().map_err(|_| LedgerError::BadDate)?;
        let day: u32 = value[8..10].parse().map_err(|_| LedgerError::BadDate)?;
        if year == 0 || !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
            return Err(LedgerError::BadDate);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Days since 1970-01-01 (proleptic Gregorian), for whole-day differences. The date is already validated.
    pub(crate) fn day_number(&self) -> i64 {
        let part = |range: std::ops::Range<usize>| self.0[range].parse::<i64>().unwrap_or(0);
        let (year, month, day) = (part(0..4), part(5..7), part(8..10));
        let year = if month <= 2 { year - 1 } else { year };
        let era = year.div_euclid(400);
        let year_of_era = year - era * 400;
        let shifted_month = if month > 2 { month - 3 } else { month + 9 };
        let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146_097 + day_of_era - 719_468
    }
}

impl TryFrom<String> for IsoDate {
    type Error = LedgerError;
    fn try_from(value: String) -> Result<Self, LedgerError> {
        Self::new(value)
    }
}

impl From<IsoDate> for String {
    fn from(value: IsoDate) -> String {
        value.0
    }
}

redacted_debug!(IsoDate);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuantityRaw {
    mantissa: i64,
    scale: u8,
}

/// A decimal number as an integer mantissa and a scale (`mantissa / 10^scale`); no floating point.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "QuantityRaw", rename_all = "camelCase")]
pub struct Quantity {
    mantissa: i64,
    scale: u8,
}

impl Quantity {
    pub fn new(mantissa: i64, scale: u8) -> Result<Self, LedgerError> {
        if scale > MAX_SCALE {
            Err(LedgerError::BadQuantity)
        } else {
            Ok(Self { mantissa, scale })
        }
    }

    pub fn mantissa(self) -> i64 {
        self.mantissa
    }

    pub fn scale(self) -> u8 {
        self.scale
    }

    /// The plain decimal text, such as `-0.25`.
    pub fn to_decimal_string(self) -> String {
        let mut digits = self.mantissa.unsigned_abs().to_string();
        let scale = usize::from(self.scale);
        if scale > 0 {
            while digits.len() <= scale {
                digits.insert(0, '0');
            }
            let at = digits.len() - scale;
            digits.insert(at, '.');
        }
        if self.mantissa < 0 {
            digits.insert(0, '-');
        }
        digits
    }
}

impl TryFrom<QuantityRaw> for Quantity {
    type Error = LedgerError;
    fn try_from(raw: QuantityRaw) -> Result<Self, LedgerError> {
        Quantity::new(raw.mantissa, raw.scale)
    }
}

redacted_debug!(Quantity);

/// An opaque handle for an account, made by the host when a statement or a provider link is bound. It is not
/// an account number: 8 to 64 characters of `a-z 0-9 -`, at least one letter, so a bare number is refused.
/// No account number, token or credential has a field anywhere in this crate.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AccountHandle(String);

impl AccountHandle {
    pub fn new(value: impl Into<String>) -> Result<Self, LedgerError> {
        let value = value.into();
        let shaped = (8..=64).contains(&value.len())
            && value
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && value.bytes().any(|b| b.is_ascii_lowercase());
        if shaped {
            Ok(Self(value))
        } else {
            Err(LedgerError::BadHandle)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AccountHandle {
    type Error = LedgerError;
    fn try_from(value: String) -> Result<Self, LedgerError> {
        Self::new(value)
    }
}

impl From<AccountHandle> for String {
    fn from(value: AccountHandle) -> String {
        value.0
    }
}

redacted_debug!(AccountHandle);

/// An ISO 4217 style currency code: three upper-case ASCII letters.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Currency([u8; 3]);

impl Currency {
    pub fn new(code: &str) -> Result<Self, LedgerError> {
        let bytes = code.as_bytes();
        if bytes.len() == 3 && bytes.iter().all(u8::is_ascii_uppercase) {
            Ok(Self([bytes[0], bytes[1], bytes[2]]))
        } else {
            Err(LedgerError::BadCurrency)
        }
    }

    pub fn as_string(self) -> String {
        self.0.iter().map(|b| char::from(*b)).collect()
    }
}

impl TryFrom<String> for Currency {
    type Error = LedgerError;
    fn try_from(value: String) -> Result<Self, LedgerError> {
        Self::new(&value)
    }
}

impl From<Currency> for String {
    fn from(value: Currency) -> String {
        value.as_string()
    }
}

redacted_debug!(Currency);

/// An amount in the currency's minor units (cents, pence) with its currency. Negative is a debit or a
/// liability as the record's own field says; no floating point anywhere.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Money {
    pub minor: i64,
    pub currency: Currency,
}

redacted_debug!(Money);

impl Money {
    pub fn new(minor: i64, currency: Currency) -> Self {
        Self { minor, currency }
    }

    /// The sum, or `None` when the currencies differ or the sum does not fit.
    pub fn checked_add(self, other: Money) -> Option<Money> {
        if self.currency != other.currency {
            return None;
        }
        Some(Money::new(
            self.minor.checked_add(other.minor)?,
            self.currency,
        ))
    }

    /// The difference, or `None` when the currencies differ or the difference does not fit.
    pub fn checked_sub(self, other: Money) -> Option<Money> {
        if self.currency != other.currency {
            return None;
        }
        Some(Money::new(
            self.minor.checked_sub(other.minor)?,
            self.currency,
        ))
    }

    /// `<minor> <CODE>`: the integer in minor units, never a formatted major amount.
    pub fn to_minor_string(self) -> String {
        format!("{} {}", self.minor, self.currency.as_string())
    }
}
