# rightkit-env

One owner of process environment reads: text, OS-string, non-empty and presence reads, and the full variable list.

- `var`, `var_result`, `var_os`, `non_empty`, `is_set`, `vars`, `vars_os` over `std::env`, so an app can ban direct environment reads in its `clippy.toml` and name one owner.
