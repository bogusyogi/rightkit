# Changelog
## 0.2.3

- Requires the task journal and attention releases that no longer link a product's device link (`rightkit-agent-task-journal` 0.3.0, `rightkit-agent-engine-attention` 0.3.0). Not compiled.

## 0.2.2

- The signed access list has the same byte order whether or not the build turns on serde_json's `preserve_order`. Relays accept both orders.

## 0.2.1

- Fixed (bogusyogi/prana#562): the sharing link asks a peer's hello again before a Send is refused on it.
- Fixed (bogusyogi/prana#1013): a phone's saved file is reported under the name it took, decided when it is whole.

## 0.2.0

- Use matching rightkit-remote-gateway 0.4 and rightkit-web-session 0.4 types in the host.

## 0.1.3

- Fixed: switching a phone's `terminal` scope off closes its connections at once, so an open SSH tunnel ends.
- Additive. `phone_access` lists `desktopRelay` and `relayWorker`; `phone_access_set` takes them. `DeviceLinkHost::sign_signal_post`.
- Additive. `phone_access` lists and `phone_access_set` takes `desktop`, the per-phone remote desktop switch.
- The SSH tunnel also carries a paired phone whose `terminal` scope the owner switched on; `phone_access` lists it and `phone_access_set` takes `terminal`.
- The `device.phone.request` line of `send.files.end` carries the transfer's chunk timing.

## 0.1.2

- Additive. The access list of a relay that keeps its own (`@rightkit/relay-worker`): a computer whose owner set the relay signs and sends each change to `/access`: paired devices, guest links, guests, and their removal. A relay that answers 404 is asked again an hour later, so the owner's own `iroh-relay` keeps working as before. A guest no longer needs a circle member marked server when the relay keeps the list. New file `relay-access.json`; new dependency `rightkit-http`.
- Requires `rightkit-mesh` 0.3.2.

## 0.1.1

- **Changed:** joining another computer (`device.join`, `device.pair.join`) is confirmed by the owner on the computer that joins, in the approval card, one answer for one join. A Linux computer with no PIN or owner key joins as before.
- Fixed: a request to erase this computer's key is taken only from a computer the owner lets add and remove devices, with an owner-check key bound to it. Any paired device could send one.

## 0.1.0

- Fixed: an unreadable phone setting is refused, not defaulted: read is deny, the chats switch is off and receive is off; an unset setting keeps its default. Not compiled.
- Security, written, not compiled: unpairing a phone ends the admin command it approved. `device.revoke` answers `stop_unconfirmed` where that cannot be confirmed (the phone is unpaired all the same); a phone revoked from elsewhere gives the event `device.phone.stop_unconfirmed` (`{deviceId, message}`).

- Fixed (not compiled): a waiting message is kept when the registry cannot be read, instead of being deleted.

- Security, written, not compiled: `ledger.history` takes the gate of `sync.*` (an owner-admitted computer of the owner's own), and removing `admit` closes that computer's open connections, its SSH tunnel with them.
- Security, written, not compiled: `activity.lease` and `browser.*` (phone door and link) are taken only from a phone, an approved cloud agent or an admitted computer; a device without `admit` is refused.
- Not compiled: `OwnerServices::push_key_changed`, called after a key set or clear that succeeded; the host no longer times it itself.
- The share link's unreachable sentence is `rightkit_send::transport::UNREACHABLE`, shared with the hosts that filter it. Not compiled.
- Additive, from a host, written, not compiled: `call_unlabelled` (a `device.*` call with no caller label: owner, link, owner-surface and preview checks), `circle_devices` (the active paired computers) and the `rightkit_engine_host::owner_run::OwnerRunLink` implementation of `DeviceLinkHost`.

- Additive, written, not compiled: `LiveMesh::history_pairings`, the paired computers and the revoked ids from one read of the registry, from the app.

- Additive, written, not compiled: `duty_request`, `kind_rule` and `phone_receive_on`, the rules in front of what a paired computer sends.

- New crate: Prana's device link host. Written, not compiled.
