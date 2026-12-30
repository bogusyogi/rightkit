//! The recovery sheet (P1.4): the same Rust data feeds the screen, the copy button, the print view and the download.
//!
//! The PDF is one A4 page in the reader's built-in Helvetica. `rightkit-pdf` draws text only with a font file the caller
//! supplies, and a browser build has none to give it; embedding one would add more to the download than this file.
#![deny(unsafe_code)]

use serde::Serialize;
use zeroize::Zeroizing;

use crate::app::app;
use rightkit_account_client::WARD;

use crate::error::{CoreError, Result};

pub const SIGN_IN_ADDRESS: &str = WARD.sign_in_address;

/// The plain words. Sign-up shows them and the sheet carries them.
pub const WARNING: [&str; 4] = [
    "This code is only for a forgotten master password.",
    "Nobody can reset that password for you, not Orthic Labs and not Cloudflare.",
    "Using the code also needs you to prove your Cloudflare account.",
    "You do not need it to sign in on a new browser.",
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoverySheet {
    pub title: &'static str,
    pub email: String,
    pub sign_in_address: &'static str,
    pub recovery_code: Zeroizing<String>,
    pub warning: [&'static str; 4],
}

impl RecoverySheet {
    pub fn new(email: &str, recovery_code: Zeroizing<String>) -> Result<RecoverySheet> {
        if email.len() > 254 || recovery_code.len() > 128 || email.chars().any(char::is_control) {
            return Err(CoreError::invalid("The recovery sheet cannot be made."));
        }
        Ok(RecoverySheet {
            title: app().recovery_sheet_title,
            email: email.to_string(),
            sign_in_address: app().sign_in_address,
            recovery_code,
            warning: WARNING,
        })
    }

    fn lines(&self) -> Zeroizing<Vec<(u8, String)>> {
        let mut lines: Vec<(u8, String)> = vec![
            (20, self.title.to_string()),
            (12, String::new()),
            (12, format!("Account: {}", self.email)),
            (12, format!("Sign-in address: {}", self.sign_in_address)),
            (12, String::new()),
            (12, "Recovery code".to_string()),
            (16, self.recovery_code.to_string()),
            (12, String::new()),
        ];
        lines.extend(self.warning.iter().map(|w| (12, (*w).to_string())));
        Zeroizing::new(lines)
    }

    /// The text the copy button puts on the clipboard.
    pub fn text(&self) -> Zeroizing<String> {
        let mut out = Zeroizing::new(String::new());
        for (_, line) in self.lines().iter() {
            out.push_str(line);
            out.push('\n');
        }
        out
    }

    /// The downloadable document.
    pub fn pdf(&self) -> Zeroizing<Vec<u8>> {
        let mut content = Zeroizing::new(Vec::<u8>::new());
        let mut y = 780i32;
        for (size, line) in self.lines().iter() {
            y -= i32::from(*size) + 10;
            content.extend_from_slice(format!("BT /F1 {size} Tf 60 {y} Td (").as_bytes());
            for c in line.chars() {
                // WinAnsi agrees with Unicode on the printable Latin-1 range; anything else cannot be drawn.
                let byte = u8::try_from(u32::from(c))
                    .ok()
                    .filter(|b| matches!(b, 0x20..=0x7e | 0xa0..=0xff))
                    .unwrap_or(b'?');
                if matches!(byte, b'(' | b')' | b'\\') {
                    content.push(b'\\');
                }
                content.push(byte);
            }
            content.extend_from_slice(b") Tj ET\n");
        }

        let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
        stream.extend_from_slice(&content);
        stream.extend_from_slice(b"endstream");
        let objects: [&[u8]; 5] = [
            b"<< /Type /Catalog /Pages 2 0 R >>",
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
            &stream,
        ];
        let mut pdf = Zeroizing::new(b"%PDF-1.4\n".to_vec());
        let mut offsets = Vec::with_capacity(objects.len());
        for (i, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            pdf.extend_from_slice(object);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        let size = objects.len() + 1;
        pdf.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n")
                .as_bytes(),
        );
        stream.fill(0);
        pdf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_independent_reader_finds_the_code_and_the_address() -> Result<()> {
        let code = "RPR1-ABCD-EFGH-JKMN-PQRS-TVWX-YZ01-2345-6789";
        let sheet = RecoverySheet::new("ward-dev+(x)\\@example.com", Zeroizing::new(code.into()))?;
        let bytes = sheet.pdf();
        let doc = lopdf::Document::load_mem(&bytes).map_err(|_| CoreError::internal())?;
        let text = doc.extract_text(&[1]).map_err(|_| CoreError::internal())?;
        for wanted in [
            code,
            SIGN_IN_ADDRESS,
            "ward-dev+(x)\\@example.com",
            WARNING[1],
        ] {
            assert!(text.contains(wanted), "missing {wanted} in {text}");
        }
        assert!(sheet.text().contains(code));
        Ok(())
    }
}
