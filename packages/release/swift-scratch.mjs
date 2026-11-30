const SCRATCH_OPTIONS = ["--scratch-path", "-scratch-path", "--build-path", "-build-path"];
export const SWIFT_SCRATCH_REFUSED = "RK_SWIFT_SCRATCH_OWNED";

export function swiftScratchOption(words) {
  const end = words.indexOf("--");
  for (const word of end < 0 ? words : words.slice(0, end)) {
    const w = String(word);
    const name = w.includes("=") ? w.slice(0, w.indexOf("=")) : w;
    if (SCRATCH_OPTIONS.includes(name)) return w;
  }
  return null;
}

export function swiftScratchRefusal(words) {
  const option = swiftScratchOption(words);
  if (option === null) return null;
  return { code: SWIFT_SCRATCH_REFUSED, message: `\`swift ${words.join(" ")}\` passes ${option.split("=")[0]}, but the broker owns SwiftPM's build state (it appends the one managed --scratch-path and never creates a second .build); send \`build\` and \`build --show-bin-path\` without it and read the product location from --show-bin-path; nothing is stripped or rewritten, so nothing was sent` };
}
