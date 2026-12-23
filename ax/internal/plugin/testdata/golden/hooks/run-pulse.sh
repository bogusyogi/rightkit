#!/bin/sh
# Run `pulse chat claude-hook` with the hook's stdin. Silent and successful when pulse is absent,
# so a computer without pulse never sees a hook error.
if ! command -v pulse >/dev/null 2>&1; then
  exit 0
fi
exec pulse chat claude-hook
