# rightkit-qa-host registry consumer

Standalone exact-pin consumer checks plain entry, refusal without a launch
token, isolated run-folder validation and peer-policy construction. It clears
the token-file environment variable before checking refusal. It creates no app
data and opens no user store. Real peer verification and restore require a
running dev-entry journey.
