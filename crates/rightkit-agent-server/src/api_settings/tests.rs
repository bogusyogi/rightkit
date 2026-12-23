#[cfg(test)]
mod tests {
    use rightkit_llm::agent_providers::{KeyStoreBackend, KeyStoreError};
    include!("tests/part_01.rs");
    include!("tests/part_02.rs");
}
