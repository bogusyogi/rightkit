
use super::*;

#[test]
fn only_a_whole_closed_tool_block_is_surfaced() {
    assert!(closed_tool_call("t1", "read_file", "{\"path\":\"a\"}", false).is_some());
    assert!(closed_tool_call("t1", "read_file", "{\"path\":", false).is_none());
    assert!(closed_tool_call("t1", "read_file", "", false).is_none());
    assert!(closed_tool_call("", "read_file", "{}", false).is_none());
}
