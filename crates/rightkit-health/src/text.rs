//! Bounded value types. Each prints a fixed placeholder under `Debug`, never its value.

use crate::HealthError;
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
            pub fn new(value: impl Into<String>) -> Result<Self, HealthError> {
                let value = value.into();
                if valid_id(&value) {
                    Ok(Self(value))
                } else {
                    Err(HealthError::BadId)
                }
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = HealthError;
            fn try_from(value: String) -> Result<Self, HealthError> {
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
    /// The evidence a record rests on (a document, a message, an entry the person made).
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
    /// The party a share grant names, as the host's grant store knows them. Opaque; never a name.
    RecipientId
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

/// A short free text: a name, a label, a dose, a unit. 1 to 400 bytes, no control character.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Text(String);

impl Text {
    pub fn new(value: impl Into<String>) -> Result<Self, HealthError> {
        let value = value.into();
        if value.is_empty() || value.len() > MAX_TEXT_BYTES || value.chars().any(char::is_control) {
            Err(HealthError::BadText)
        } else {
            Ok(Self(value))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Text {
    type Error = HealthError;
    fn try_from(value: String) -> Result<Self, HealthError> {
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
    pub fn new(value: impl Into<String>) -> Result<Self, HealthError> {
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
            return Err(HealthError::BadDate);
        }
        let year: u32 = value[0..4].parse().map_err(|_| HealthError::BadDate)?;
        let month: u32 = value[5..7].parse().map_err(|_| HealthError::BadDate)?;
        let day: u32 = value[8..10].parse().map_err(|_| HealthError::BadDate)?;
        if year == 0 || !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
            return Err(HealthError::BadDate);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for IsoDate {
    type Error = HealthError;
    fn try_from(value: String) -> Result<Self, HealthError> {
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
    pub fn new(mantissa: i64, scale: u8) -> Result<Self, HealthError> {
        if scale > MAX_SCALE {
            Err(HealthError::BadQuantity)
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

    /// The mantissa at a larger or equal scale, widened so the arithmetic on it cannot overflow in practice;
    /// `None` when `scale` is below this quantity's own.
    pub(crate) fn at_scale(self, scale: u8) -> Option<i128> {
        let diff = u32::from(scale.checked_sub(self.scale)?);
        i128::from(self.mantissa).checked_mul(10i128.checked_pow(diff)?)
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
    type Error = HealthError;
    fn try_from(raw: QuantityRaw) -> Result<Self, HealthError> {
        Quantity::new(raw.mantissa, raw.scale)
    }
}

redacted_debug!(Quantity);
