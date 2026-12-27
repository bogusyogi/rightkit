//! AcroForm fill for the host: typed inputs from the page, a bounded value list, and a read-back
//! check before any result is reported as written.
//!
//! The engine ([`crate::forms`]) does the writing and refuses what it cannot honour (unknown or
//! read-only fields, a value that is not an option, an XFA form, a signed document). This module
//! adds the boundary rules: the input is bounded and validated, a field may appear once, and the
//! bytes it returns are read back and compared with every value that was asked for. A mismatch is
//! [`FormsHostError::ReadBack`], never a success.
//!
//! Gated on the `forms` feature (declared in `host/mod.rs`).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::forms::{self, FieldValue, FillOutcome, FormError, FormField, FormOptions};

/// Most field values accepted in one fill.
pub const MAX_VALUES: usize = 5_000;
/// Most characters in one text or choice value.
pub const MAX_VALUE_CHARS: usize = 20_000;
/// Most options in one multi-select value.
pub const MAX_CHOICES: usize = 1_000;
/// Longest accepted fully qualified field name.
pub const MAX_NAME_CHARS: usize = 1_024;

/// Errors of the form host. Every one means nothing is reported as written.
#[derive(Debug, thiserror::Error)]
pub enum FormsHostError {
    #[error("nothing to fill: no field values were given")]
    NothingToWrite,
    #[error("too many field values ({0}); the limit is {max}", max = MAX_VALUES)]
    TooManyValues(usize),
    #[error("a field name is empty or longer than {max} characters", max = MAX_NAME_CHARS)]
    BadName,
    #[error("field {0:?} is given more than once")]
    Duplicate(String),
    #[error("the value for field {0:?} is longer than {max} characters", max = MAX_VALUE_CHARS)]
    ValueTooLong(String),
    #[error("the value for field {0:?} lists too many options")]
    TooManyChoices(String),
    #[error(transparent)]
    Form(#[from] FormError),
    #[error("the saved form does not hold the value written for field {0:?}")]
    ReadBack(String),
}

impl FormsHostError {
    /// Stable snake_case code.
    pub fn code(&self) -> &'static str {
        match self {
            FormsHostError::NothingToWrite => "nothing_to_write",
            FormsHostError::TooManyValues(_) => "too_many_values",
            FormsHostError::BadName => "bad_name",
            FormsHostError::Duplicate(_) => "duplicate_field",
            FormsHostError::ValueTooLong(_) => "value_too_long",
            FormsHostError::TooManyChoices(_) => "too_many_choices",
            FormsHostError::Form(error) => error.code(),
            FormsHostError::ReadBack(_) => "read_back_mismatch",
        }
    }
}

/// One value as the page sends it. The tag is `kind`, the payload fields are camelCase.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FormInputValue {
    /// Text field text, or the text of an editable combo box.
    Text { text: String },
    /// Check box on or off.
    Checked { checked: bool },
    /// One option of a combo box, list box or radio group (export value or state name).
    Choice { choice: String },
    /// Several options of a multi-select list box.
    Choices { choices: Vec<String> },
}

/// One field and the value to set on it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormFieldInput {
    /// Fully qualified field name, as [`list_fields`] reports it.
    pub name: String,
    pub value: FormInputValue,
}

/// What a fill changed, for the page to show.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FormFillReport {
    /// Fields whose value was set and given a generated appearance.
    pub regenerated: Vec<String>,
    /// Fields whose value was set but drawn by the viewer (`/NeedAppearances`).
    pub without_appearance: Vec<String>,
    pub need_appearances: bool,
}

impl From<&FillOutcome> for FormFillReport {
    fn from(outcome: &FillOutcome) -> Self {
        FormFillReport {
            regenerated: outcome.regenerated.clone(),
            without_appearance: outcome.without_appearance.clone(),
            need_appearances: outcome.need_appearances,
        }
    }
}

/// Lists the fields of a form. Read-only; a file with no form is [`FormError::NoForm`].
pub fn list_fields(bytes: &[u8]) -> Result<Vec<FormField>, FormsHostError> {
    Ok(forms::list_fields(bytes)?)
}

/// Fills the given fields and returns the new bytes, read back and checked. `options` is the
/// caller's decision on XFA-only and signed files; the default refuses both.
pub fn fill(
    bytes: &[u8],
    inputs: &[FormFieldInput],
    options: &FormOptions,
) -> Result<FillOutcome, FormsHostError> {
    if inputs.is_empty() {
        return Err(FormsHostError::NothingToWrite);
    }
    if inputs.len() > MAX_VALUES {
        return Err(FormsHostError::TooManyValues(inputs.len()));
    }
    let mut seen: HashSet<&str> = HashSet::with_capacity(inputs.len());
    let mut values: Vec<(String, FieldValue)> = Vec::with_capacity(inputs.len());
    for input in inputs {
        let name = input.name.as_str();
        if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
            return Err(FormsHostError::BadName);
        }
        if !seen.insert(name) {
            return Err(FormsHostError::Duplicate(input.name.clone()));
        }
        values.push((
            input.name.clone(),
            to_field_value(&input.name, &input.value)?,
        ));
    }

    let outcome = forms::set_values(bytes, &values, options)?;
    read_back(&outcome.bytes, &values)?;
    Ok(outcome)
}

fn to_field_value(name: &str, value: &FormInputValue) -> Result<FieldValue, FormsHostError> {
    match value {
        FormInputValue::Text { text } => {
            if text.chars().count() > MAX_VALUE_CHARS {
                return Err(FormsHostError::ValueTooLong(name.to_string()));
            }
            Ok(FieldValue::Text(text.clone()))
        }
        FormInputValue::Checked { checked } => Ok(FieldValue::Checked(*checked)),
        FormInputValue::Choice { choice } => {
            if choice.chars().count() > MAX_VALUE_CHARS {
                return Err(FormsHostError::ValueTooLong(name.to_string()));
            }
            Ok(FieldValue::Choice(choice.clone()))
        }
        FormInputValue::Choices { choices } => {
            if choices.len() > MAX_CHOICES {
                return Err(FormsHostError::TooManyChoices(name.to_string()));
            }
            if choices.iter().any(|c| c.chars().count() > MAX_VALUE_CHARS) {
                return Err(FormsHostError::ValueTooLong(name.to_string()));
            }
            Ok(FieldValue::Choices(choices.clone()))
        }
    }
}

/// Line endings are compared as `\n`: a text value is stored as the page sent it, but a reader
/// may hand back the same text with the other ending.
fn same_text(stored: Option<&str>, asked: &str) -> bool {
    stored.unwrap_or("").replace("\r\n", "\n") == asked.replace("\r\n", "\n")
}

/// Reads the written bytes back and confirms every requested value is there.
fn read_back(bytes: &[u8], values: &[(String, FieldValue)]) -> Result<(), FormsHostError> {
    let fields = forms::list_fields(bytes)?;
    for (name, value) in values {
        let field = fields
            .iter()
            .find(|f| f.name == *name)
            .ok_or_else(|| FormsHostError::ReadBack(name.clone()))?;
        let holds = match value {
            FieldValue::Text(text) => same_text(field.value.as_deref(), text),
            FieldValue::Checked(on) => field.checked == Some(*on),
            FieldValue::Choice(choice) => {
                field.value.as_deref() == Some(choice.as_str())
                    || field.selected.iter().any(|s| s == choice)
            }
            FieldValue::Choices(choices) => {
                choices.iter().all(|c| field.selected.contains(c))
                    && field.selected.iter().all(|s| choices.contains(s))
            }
            // `fill` never builds a reset value; a reset is not a fill.
            FieldValue::Reset => false,
        };
        if !holds {
            return Err(FormsHostError::ReadBack(name.clone()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_messages_state_the_checked_constants() {
        let values = FormsHostError::TooManyValues(MAX_VALUES + 1).to_string();
        assert!(
            values.contains(&format!("limit is {MAX_VALUES}")),
            "{values}"
        );
        let name = FormsHostError::BadName.to_string();
        assert!(
            name.contains(&format!("{MAX_NAME_CHARS} characters")),
            "{name}"
        );
        let value = FormsHostError::ValueTooLong("f".into()).to_string();
        assert!(
            value.contains(&format!("{MAX_VALUE_CHARS} characters")),
            "{value}"
        );
    }
}
