pub mod shapes;

pub use shapes::Shape;

pub fn total_area(items: &[Box<dyn Shape>]) -> f64 {
    items.iter().map(|item| item.area()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_total_is_zero() {
        assert_eq!(total_area(&[]), 0.0);
    }
}
