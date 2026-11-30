#!/bin/sh

set -eu
LSR=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
name="${1:?usage: lsclean.sh <AppName.app>}"

"$LSR" -dump \
  | sed -n 's/^[[:space:]]*path:[[:space:]]*\(.*'"$name"'\) (0x[0-9a-f]*)$/\1/p' \
  | sort -u \
  | while IFS= read -r p; do
      case "$p" in
        /Applications/*) ;;
        *) "$LSR" -u "$p" 2>/dev/null && echo "unregistered: $p" ;;
      esac
    done

echo "done. (a fresh build re-registers the build-folder copy — re-run then.)"
