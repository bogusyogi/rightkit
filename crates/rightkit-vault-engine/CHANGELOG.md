# Changelog

## 0.1.0

- First release. What RightPass kept in its own engine and any vault app needs: `ImportHost` (`vault.import.*`, `vault.export.*`), `HealthHost` (`vault.health.*`), `PasskeyHost` (`vault.passkey.*` for one signed sibling program), `BrowserGuard` (is an agent at work?) and `ssh::SshHost` (one SSH agent endpoint for each paired agent).
- `WindowModule` with `hook` and `commands`: adds a module's methods to the window's command set and to nothing else.
- `SiblingService`: a local service for one program, checked on every call by its signature and by being the file beside the engine.
- No product name: services, programs, signers, the exporter's name and folder prefixes come from the app.
