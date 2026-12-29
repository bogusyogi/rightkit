#[allow(unused_imports)]
use super::*;

/// Most characters of a PDF's text one call returns.
pub(crate) const MAX_PDF_TEXT_CHARS: usize = 8000;

/// A PDF's page count and the text its pages show, read by `rightkit-pdf` from the document's
/// own structure. Bytes that only look like text are never returned.
pub(crate) fn read_pdf_summary(path: &Path, args: &Value) -> ToolResult {
    let bytes = match read_bounded_bytes(path, MAX_PDF_BYTES, "PDF") {
        Ok(bytes) => bytes,
        Err(error) => return ToolResult::error(error),
    };
    if !bytes.starts_with(b"%PDF-") {
        return ToolResult::error(format!("'{}' is not a valid PDF header", path.display()));
    }
    let mut pdf = match PdfTextReader::open(&bytes) {
        Ok(pdf) => pdf,
        Err(PdfTextError::Encrypted) => {
            return ToolResult::error(format!(
                "unsupported: '{}' is an encrypted PDF. No text was read.",
                path.display()
            ))
        }
        Err(error) => {
            return ToolResult::error(format!("'{}' could not be read: {error}", path.display()))
        }
    };
    let page_count = pdf.page_count();
    if page_count > MAX_PDF_PAGES {
        return ToolResult::error(format!(
            "PDF has {page_count} pages; maximum supported count is {MAX_PDF_PAGES}"
        ));
    }
    let requested_page = args["page"].as_u64().map(|v| v as usize);
    let requested_page_limit = args["page_limit"].as_u64().map(|v| v as usize);
    if requested_page_limit.is_some_and(|limit| limit == 0 || limit > MAX_PDF_PAGE_WINDOW) {
        return ToolResult::error(format!(
            "PDF page_limit must be between 1 and {MAX_PDF_PAGE_WINDOW}"
        ));
    }
    if let Some(page) = requested_page {
        if page == 0 {
            return ToolResult::error("PDF page must be 1 or greater.");
        }
        if page > page_count {
            return ToolResult::error(format!(
                "PDF page {page} is out of range; document has {page_count} pages."
            ));
        }
    }

    let numbered = requested_page.is_some() || requested_page_limit.is_some();
    let first = requested_page.unwrap_or(1);
    let last = if numbered {
        page_count.min(first + requested_page_limit.unwrap_or(1) - 1)
    } else {
        page_count
    };
    let mut parts: Vec<String> = Vec::new();
    let mut chars = 0;
    let (mut incomplete, mut unreadable) = (Vec::new(), Vec::new());
    for number in first..=last {
        // One character over the cap, so `truncate_chars` says that text was left out.
        if chars > MAX_PDF_TEXT_CHARS {
            break;
        }
        let text = match pdf.page(number as u32) {
            Ok(page) => {
                if page.incomplete {
                    incomplete.push(number);
                }
                page.text
            }
            Err(_) => {
                unreadable.push(number);
                String::new()
            }
        };
        let text = text.trim();
        let part = match (numbered, text.is_empty()) {
            (true, true) => format!("page {number}:\n[no extractable text on this page]"),
            (true, false) => format!("page {number}:\n{text}"),
            (false, true) => continue,
            (false, false) => text.to_string(),
        };
        chars += part.chars().count();
        parts.push(part);
    }
    let mut out = format!(
        "PDF file: {}\nsize: {} bytes\npages: {}\n\nExtracted text:\n{}",
        path.display(),
        bytes.len(),
        page_count,
        if parts.is_empty() {
            "[no extractable text found]".to_string()
        } else {
            truncate_chars(&parts.join("\n\n"), MAX_PDF_TEXT_CHARS)
        }
    );
    for (pages, what) in [
        (incomplete, "may show text that is missing above"),
        (unreadable, "could not be read"),
    ] {
        if !pages.is_empty() {
            let first: Vec<String> = pages.iter().take(20).map(usize::to_string).collect();
            let more = match pages.len() - first.len() {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            out.push_str(&format!(
                "\n[pages that {what}: {}{more}]",
                first.join(", ")
            ));
        }
    }
    ToolResult::ok(out)
}

pub(crate) fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars).collect();
    out.push_str("\n[truncated]");
    out
}
