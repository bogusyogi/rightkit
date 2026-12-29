# rightkit-vault-workload

Vault access for a machine that runs without a person, such as a build runner or a server. The owner enrols the machine from their app and gives it a signed credential that names which agents may run there, which shared credentials they may use through which typed actions, and until when.

The machine never holds a key of the owner's vault. An agent on it never sees a secret: it asks for an action by name, and the broker runs it.

## Parts

| Part | Feature | What it does |
| --- | --- | --- |
| `credential`, `signed`, `revocation`, `package`, `seal`, `gate`, `oidc` | none | The documents and the rules. No clock, file or network. |
| `owner::WorkloadHost` | `owner` | The commands `vault.workload.*` for the owner's window: enrol, issue, list, revoke. |
| `broker` | `broker` | Enrolment on the machine, its state directory, and the local service agents connect to. |

The app supplies names, wording and screens: the service name, the agent label, where events are shown, and how the enrolment messages are moved.

## Limits a credential has

- It lives at most 90 days and is signed by the owner's issuer key, which the machine pins during enrolment.
- Each secret is sealed to one machine's key and covered by the signature.
- An agent is a program path and a system user, checked by the operating system.
- A standing grant covers one typed action, with a budget, and is renewed only while the credential counts.
- Revocation is a signed list with a rising number. With an online address the broker sees a new list within seconds; without one, the owner applies it by hand and the expiry is the bound.
- Once the credential is revoked or expired, the broker revokes its agents and removes the shared credentials from the machine.

## Job sign-in

The broker reports each agent's id and, once, its capability token (`Event::AgentToken`); start the agent's MCP server with
the token in `RIGHTKIT_VAULT_MCP_TOKEN`. The broker keeps only the token's digest.

On a machine that runs many jobs under one user, bind an agent to a job with `oidc`: `issuer`, `keys_url`, `audience`, `subject` and optional `claims`. The agent then calls `vault.workload.identify` with `{principal_id, token}` before its hello.

- RS256 and ES256 only. All values are compared exactly; patterns are refused.
- The audience must be the token's only one.
- A token is accepted once, and the list of used ones survives a restart.
- The identity belongs to one connection. Its grants never outlive the token.

`keys_url` must be a public https address. An issuer on a private network is not supported.

## What it does not do

- It does not protect the machine from its own administrator, who can read the key file.
- Files are removed, not overwritten.
- It does not publish the revocation list; the owner's app does.
- The constructions here have had no outside cryptographic review yet.
