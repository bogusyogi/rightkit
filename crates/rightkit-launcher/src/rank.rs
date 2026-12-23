//! Ranking and keyword matching for typed text.

/// Scores `name` against the letters of `query` in order; `None` when a letter is missing or
/// the query is blank. Runs, word starts and a matching prefix score higher.
pub fn score(query: &str, name: &str) -> Option<i32> {
    let q: Vec<char> = query
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    if q.is_empty() {
        return None;
    }
    let mut qi = 0;
    let mut score = 0i32;
    let mut previous: Option<usize> = None;
    for (i, c) in n.iter().enumerate() {
        if qi >= q.len() || *c != q[qi] {
            continue;
        }
        score += 10;
        if i > 0 && previous == Some(i - 1) {
            score += 15;
        }
        if i == 0 || !n[i - 1].is_alphanumeric() {
            score += 25;
        }
        previous = Some(i);
        qi += 1;
    }
    if qi != q.len() {
        return None;
    }
    let lowered: String = n.iter().collect();
    let joined: String = q.iter().collect();
    if lowered.starts_with(&joined) {
        score += 200;
    } else if lowered.contains(&joined) {
        score += 80;
    }
    Some(score - (n.len() as i32 - q.len() as i32))
}

/// The text after `keyword` when it is the first word of `text`.
pub fn keyword_argument(text: &str, keyword: &str) -> Option<String> {
    let key = keyword.trim().to_lowercase();
    if key.is_empty() {
        return None;
    }
    let mut parts = text.splitn(2, ' ');
    let first = parts.next()?;
    (first.to_lowercase() == key).then(|| parts.next().unwrap_or("").trim().to_string())
}

/// The argument for an item with a `keyword`, or the whole text when it matches `name`.
pub fn matches_item(text: &str, keyword: &str, name: &str) -> Option<String> {
    if let Some(argument) = keyword_argument(text, keyword) {
        return Some(argument);
    }
    (text.chars().count() >= 2 && score(text, name).is_some()).then(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prefix_outranks_scattered_letters() {
        assert!(score("cal", "Calculator") > score("cal", "Control panel"));
        assert_eq!(score("xyz", "Calculator"), None);
        assert_eq!(score("  ", "Calculator"), None);
    }

    #[test]
    fn a_keyword_takes_the_rest_as_its_argument() {
        assert_eq!(keyword_argument("GH  rust ", "gh"), Some("rust".into()));
        assert_eq!(keyword_argument("ghx", "gh"), None);
        assert_eq!(matches_item("git", "gh", "GitHub"), Some("git".into()));
        assert_eq!(matches_item("g", "gh", "GitHub"), None);
    }
}
