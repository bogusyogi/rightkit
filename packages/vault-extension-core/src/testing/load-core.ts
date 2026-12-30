// Loaded ahead of every test file (node --import): the compiled tests find the core's bytes beside them.
import { readFileSync } from "node:fs";
import { loadCoreSync } from "../loader.js";

loadCoreSync(readFileSync(new URL("../pkg/core_bg.wasm", import.meta.url)));
