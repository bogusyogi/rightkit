# rightkit-control

Temporary compatibility exports for the control split. New product command hosts use
rightkit-agent-tools. Private dev entries use rightkit-qa-host. Remove this crate after
the last legacy consumer migrates.

Never ship it: the release tools refuse an app that contains it. See "Moving an app" in the rightkit-qa-host README.
