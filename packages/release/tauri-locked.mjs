import { carriedCargoMapOf } from "./stage-seam.mjs";

export function lockedTauriArgs(args, env = process.env) {
  const list = args.map(String);
  if (!carriedCargoMapOf(env)?.map) return args;
  const at = list.indexOf("tauri");
  if (at < 0 || !["build", "dev"].includes(list[at + 1])) return args;
  const separator = list.indexOf("--", at + 2);
  if (separator < 0) return [...list, "--", "--locked"];
  const own = list.slice(separator + 1);
  const end = own.indexOf("--");
  if ((end < 0 ? own : own.slice(0, end)).some((w) => w === "--locked" || w === "--frozen")) return args;
  return [...list.slice(0, separator + 1), "--locked", ...own];
}
