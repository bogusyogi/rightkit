# Changelog

## 0.3.0

- Server programs: `Body.programs` (user, systemd unit, named keys), `vault.workload.issue` takes `programs`, and on Linux the broker hands each program its own keys in memory: a token socket checked against the peer's user, and a root-only socket for systemd's `LoadCredential=`. `broker::issue_token`, `broker::fetch_key`, the `token`, `get` and `protect-key` commands.
- The broker refuses to start when another user could read or replace its state or key file, or a program runs as its user or root.
- **Breaking:** a credential with agents is refused unless the host sets `Options::same_user_agents` (the broker program does not): the agent endpoint admits only the broker's own user, who can read the machine key. `Options` has new fields and `Event` new variants.
- `broker::protect_key` seals the machine key with `systemd-creds` (TPM and host key, or host key), else a root-only file. macOS and Windows keep it in the credential store.
- At most 256 shares (was 32).

## 0.2.0

- Requires `rightkit-vault-agent` 0.3.0: an agent starts with its capability token in `RIGHTKIT_VAULT_MCP_TOKEN` as well as its id.
- **Breaking:** new `Event::AgentToken`, reported once when the broker pairs an agent. The host must show it to the operator and must not log it. A broker upgraded over an existing state directory reports one for each agent on its first start.

## 0.1.2

- Requires `rightkit-vault-sync` 0.2.0.

## 0.1.1

- With `broker`: `broker::enroll_interactive` runs the whole enrolment with a person at a terminal, and `broker::cli::run` is the whole broker program. The app passes its names and every word a person reads.
- `Verdict::as_str`.
- New `broker::flags` and `broker::read_document`: the flag reader and the bounded document reader. A document over the limit is refused as too large; it is no longer cut short first.
- Tests for enrolling a machine and erasing it on revocation.

## 0.1.0

- First release: the workload broker that lived in the RightPass app, as a package. Document formats, key derivations and the state directory are unchanged, so an enrolled machine keeps working.
- `owner` feature: `WorkloadHost` takes its directory and an opened credential store from the app. An agent now needs the system user that runs it.
- `broker` feature: `Enrollment` is a set of steps the host drives, `start` returns a `Broker` the host holds, and events go to the host instead of the terminal.
- Job sign-in: an agent can be bound to a job by OIDC issuer, audience, subject and claims (GitHub Actions, Kubernetes). A token is good once, and grants given for it end with it. A broker from before this field refuses such a credential.
