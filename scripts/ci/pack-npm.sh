#!/usr/bin/env bash
# Builds and packs one RightKit npm package for publish-npm-owner.yml: pack-npm.sh packages/<name> <new output folder>.
# The archive is refused when a file its package.json points to is missing, or when a `workspace:` range is left in it.
set -euo pipefail
# A backslash path (Node on Windows) is read as an escape by bash and by require: both arguments take forward slashes.
package="${1//\\//}"; out="${2//\\//}"
name=$(node -p "require('./$package/package.json').name")
mkdir -p "$out"
if [ "${PINS_CHECK:-}" = true ]; then
  # A check runs before the sibling it pins is released: publish-pins names each pin that npm does not hold, and the check goes on.
  pins=0
  pins_out=$(node scripts/ci/publish-pins.mjs "$name" 2>&1) || pins=$?
  printf '%s\n' "$pins_out" >&2
  if [ "$pins" != 0 ]; then
    # Only the answer "not published yet" goes on; every other pin problem, or a failure with no named problem, is red.
    total=$(grep -c '::error::' <<< "$pins_out" || true)
    other=$(grep '::error::' <<< "$pins_out" | grep -v 'which npm does not hold' || true)
    if [ "$total" = 0 ] || [ -n "$other" ]; then echo "::error::pins of $name: a pin problem other than not published yet, named above" >&2; exit 1; fi
    echo "pins of $name: a pinned sibling is not published yet (named above); a publication of $name refuses it" >&2
  fi
else
  node scripts/ci/publish-pins.mjs "$name"
fi
pnpm install --filter rightkit-shared --filter "$name..." --frozen-lockfile --ignore-scripts
# The build is the gate's npm build of this package's closure (select.mjs pnpmBuildClosureArgs), the same one the gate runs before a unit's test.
closure=()
while IFS= read -r arg; do closure+=("$arg"); done < <(node --input-type=module -e 'import { pnpmBuildClosureArgs } from "./scripts/ci/select.mjs"; for (const arg of pnpmBuildClosureArgs([process.argv[1]])) console.log(arg);' "$name")
pnpm "${closure[@]}"
(cd "$package" && pnpm pack --out "$out/package.tgz")
(cd "$out" && mkdir check && tar -xzf package.tgz -C check) # from inside: GNU tar on Windows takes "D:" for the name of a machine
node - "$out/check/package" <<'JS'
const fs = require("node:fs"), path = require("node:path");
const root = process.argv[2], text = fs.readFileSync(path.join(root, "package.json"), "utf8"), manifest = JSON.parse(text);
const files = new Set();
const collect = (value) => {
  if (typeof value === "string") { if (!value.includes("*")) files.add(value); }
  else if (value && typeof value === "object") Object.values(value).forEach(collect);
};
[manifest.main, manifest.module, manifest.types, manifest.bin, manifest.exports].forEach(collect);
const missing = [...files].filter((file) => !fs.existsSync(path.join(root, file)));
if (missing.length) { console.error(`::error::${manifest.name}: the packed archive lacks ${missing.join(", ")}`); process.exit(1); }
if (/"workspace:/.test(text)) { console.error(`::error::${manifest.name}: the packed manifest still has a workspace: range`); process.exit(1); }
console.log(`${manifest.name}@${manifest.version}: ${files.size} named files are in the archive`);
JS
