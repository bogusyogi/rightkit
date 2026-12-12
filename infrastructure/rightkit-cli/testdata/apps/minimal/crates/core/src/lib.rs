//! The library every other crate of the app builds on.

/// A greeting for `name`.
pub fn greeting(name: &str) -> String {
    format!("hello, {name}")
}

#[cfg(test)]
mod tests {
    use super::greeting;

    #[test]
    fn greets_by_name() {
        assert_eq!(greeting("gate"), "hello, gate");
    }
}
