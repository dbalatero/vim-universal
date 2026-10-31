pub fn greeting() -> &'static str {
    "Hello from Rust!"
}

#[cfg(test)]
mod tests {
    use super::greeting;

    #[test]
    fn returns_expected_greeting() {
        assert_eq!(greeting(), "Hello from Rust!")
    }
}
