//! `set_home_dir` is set once per process, so it has its own test binary.

#[test]
fn a_named_home_is_the_one_answered_and_the_first_name_stays() {
    let named = std::env::temp_dir().join("rk-agent-config-named-home");
    assert!(rightkit_agent_config::set_home_dir(&named));
    assert_eq!(rightkit_agent_config::os_home_dir(), Some(named.clone()));
    assert!(!rightkit_agent_config::set_home_dir(&std::env::temp_dir()));
    assert_eq!(rightkit_agent_config::os_home_dir_required(), named);
}
