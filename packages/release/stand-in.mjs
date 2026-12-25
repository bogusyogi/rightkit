import { appendFileSync } from "node:fs";
import { signUninstaller } from "file:///D:/scratch/rk-stream/packages/release/sign-uninstaller.mjs";
process.exit(signUninstaller(process.argv.slice(2), { sign: ([f]) => { appendFileSync(f, "RK-TEST-SIGNED"); return 0; } }));
