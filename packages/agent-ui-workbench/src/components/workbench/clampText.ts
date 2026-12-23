const CLAMP_CHARS = 160;
const CLAMP_LINES = 3;

/** Text long enough to be shown shortened first. */
export function isClampedText(text: string): boolean {
  return text.length > CLAMP_CHARS || text.split("\n").length > CLAMP_LINES;
}
