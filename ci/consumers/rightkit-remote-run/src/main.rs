use rightkit_remote_run::{
    argument_shows_as_written, bound_digest, branch_ok, chunk, is_commit_sha, plain_arg, read_from,
    repo_slug, shows_as_written,
};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    check("a flag is plain", plain_arg("--release", 64));
    check("a parent path is refused", !plain_arg("a/../b", 64));
    check("an absolute path is refused", !plain_arg("/etc", 64));
    check("a branch is accepted", branch_ok("feature/one", 64));
    check("a flag is not a branch", !branch_ok("-x", 64));
    check("a full commit id", is_commit_sha(&"a".repeat(40)));
    check("a short commit id is refused", !is_commit_sha("abc123"));
    check(
        "the slug is read",
        repo_slug("git@host:Owner/Name.git").as_deref() == Some("owner/name"),
    );
    check(
        "a bidi character is refused",
        !shows_as_written("a\u{202E}b"),
    );
    check(
        "an argument may hold a newline",
        argument_shows_as_written("a\nb"),
    );
    check(
        "joined parts differ",
        bound_digest(&["ab"], &[]) != bound_digest(&["a", "b"], &[]),
    );
    check(
        "a split character waits",
        chunk("aé".as_bytes(), 0, false, 2) == ("a".to_string(), 1),
    );
    let missing = read_from(std::path::Path::new("no-such-file"), 0, 8, |_| {});
    check("a missing file reads empty", missing.is_empty());
    println!("OK rightkit-remote-run 0.1.0 (registry consumer, public API)");
}
