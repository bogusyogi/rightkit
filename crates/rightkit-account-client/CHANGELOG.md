# Changelog

## 0.1.5

- `AppProfile::sign_in_again_request`: another access ticket while a sign-in is current.
- Fixed: `WARD.sign_in_address` is the page people sign in on, `https://ward.orthiclabs.com/login`.

## 0.1.4

- `AppSignIn::state_for` and `AppSignIn::finish_with`, for a listener that checks the state itself.

## 0.1.3

- `AppSignIn`: a desktop or phone app signs in through the person's own browser. `AppProfile` has `app_return` and `app_sign_in_domain`.

## 0.1.2

- `PRANA` has one address, `prana.orthiclabs.com`, for accounts and the app.

## 0.1.1

- `AppProfile` with `WARD` and `PRANA`: everything signed, derived from, checked or named for one app. Requests and the password verifier are methods of it; the free functions stay Ward's, byte for byte.

## 0.1.0

- First version: the verifier, sign-up and sign-in.
