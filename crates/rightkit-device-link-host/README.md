# rightkit-device-link-host

The host of a device link: one computer's pairing, paired devices, device circle, mesh, phone door, mailbox and relay admission, as one service.

- **Start:** `circle_root` and `take_circle_lock` give the state folder and the lock; `DeviceLinkHost::start(DeviceHostInit)` starts the host. When another app hosts the circle, the host starts nothing and refuses each call.
- **Use:** `call(method, params)` serves the names in `METHODS`; `TOPICS` are the events it sends.
- **The app supplies:** `DeviceApp` (settings, sentences, events), `PeerWork` (what paired devices ask of it), `OwnerServices` (phone alerts, push key, Google sign-in), a `SharePort` (`rightkit_send::mesh::Mesh`) and a `MailPort` (`rightkit_mesh::mail_route::MailSlot`).
- **Feature `sync`:** the circle's records travel between the owner's computers.

It is a crate of its own because it uses `rightkit-remote-gateway` and `rightkit-web-session`, which reach `rightkit-mesh` through the task journal: inside `rightkit-mesh` it would be a circle.
