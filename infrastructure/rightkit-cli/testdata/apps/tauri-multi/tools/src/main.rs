//! `rightapp-tools`: prints what the engine would answer, without starting it.

fn main() {
    println!("{}", rightapp_protocol::pong("tools"));
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_tool_and_the_engine_agree() {
        assert!(rightapp_protocol::pong("tools").starts_with("pong"));
    }
}
