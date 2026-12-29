# rightkit-remote-gateway-tools

The half of `rightkit-remote-gateway` that acts on this computer, and the policy it needs: settings and owner settings, the protected store, local approvals, the per-chat unlock, the activity trail, folder confinement, and the files, terminal, process, screen, app launch, media and clipboard tools.

Hosts depend on `rightkit-remote-gateway`, which re-exports every module here at the same path and supplies the call dispatch and the approval hooks (`init`). Do not depend on this crate directly.
