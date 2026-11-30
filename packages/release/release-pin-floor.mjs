import { DIRECT_ROUTE_RELEASE_FLOOR } from "./cargo-target-shim.mjs";

export const RELEASE_PIN_BELOW_FLOOR = "RK_RELEASE_PIN_BELOW_FLOOR";
const PACKAGE = "@rightkit/release";
const DEPENDENCY_TABLES = ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"];

const triple = (text) => { const m = /^(\d+)\.(\d+)\.(\d+)(?:[-+].*)?$/.exec(String(text ?? "").trim()); return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null; };

export function compareVersions(a, b) {
  const x = triple(a), y = triple(b);
  if (!x || !y) return null;
  for (let i = 0; i < 3; i += 1) if (x[i] !== y[i]) return x[i] < y[i] ? -1 : 1;
  return 0;
}

export function exactPinOf(spec) {
  const m = /^=?\s*(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)$/.exec(String(spec ?? "").trim());
  return m ? m[1] : null;
}

export function releasePinFloorProblem({ packageJsonText, installedVersion = null, floor = DIRECT_ROUTE_RELEASE_FLOOR, where = "package.json" }) {
  let manifest;
  try { manifest = JSON.parse(packageJsonText); } catch { return null; }
  const specs = DEPENDENCY_TABLES.map((t) => manifest?.[t]?.[PACKAGE]).filter((v) => typeof v === "string");
  if (!specs.length) return null;
  const fix = `set ${PACKAGE} to =${floor} or newer in ${where} (every app moves to the same pinned version), reinstall, and run again`;
  for (const spec of specs) {
    const pin = exactPinOf(spec);
    if (pin !== null && compareVersions(pin, floor) === -1) return { code: RELEASE_PIN_BELOW_FLOOR, message: `${RELEASE_PIN_BELOW_FLOOR}: ${where} pins ${PACKAGE}@${pin}, below the host gate's floor ${floor} for compile stages: its own right-release child would carry non-compiling cargo calls to the broker, which refuses them (GC-A11); ${fix}` };
  }
  if (installedVersion !== null && compareVersions(installedVersion, floor) === -1) return { code: RELEASE_PIN_BELOW_FLOOR, message: `${RELEASE_PIN_BELOW_FLOOR}: the installed ${PACKAGE} is ${installedVersion} (${where} asks ${specs.join(", ")}), below the host gate's floor ${floor} for compile stages: its own right-release child would carry non-compiling cargo calls to the broker, which refuses them (GC-A11); ${fix}` };
  return null;
}

export function releasePinBehindHostNote({ packageJsonText, hostVersion, where = "package.json" }) {
  let manifest;
  try { manifest = JSON.parse(packageJsonText); } catch { return null; }
  const pins = DEPENDENCY_TABLES.map((t) => manifest?.[t]?.[PACKAGE]).filter((v) => typeof v === "string").map(exactPinOf).filter((pin) => pin !== null);
  const older = pins.filter((pin) => compareVersions(pin, hostVersion) === -1).sort((a, b) => compareVersions(a, b));
  if (!older.length) return null;
  return `${where} pins ${PACKAGE}@${older[0]}; the host gate is ${hostVersion}. The gate's stages run the host gate's copy; a command typed by hand in the app runs the pinned ${older[0]}, whose rules can differ`;
}
