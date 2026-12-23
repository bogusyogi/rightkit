//! Finding a known program in the CSV listing of `tasklist /FO CSV /NH`.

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_known_process_in_the_listing_wins() {
        let known = [("beta", "Beta"), ("alpha", "Alpha")];
        let listing = "\"System\",\"4\"\r\n\"Alpha64.exe\",\"8\"\r\n\"beta.exe\",\"9\"\r\n";
        assert_eq!(first_listed(listing, &known), Some("Alpha"));
        assert_eq!(first_listed("\"other.exe\",\"1\"", &known), None);
    }
}
