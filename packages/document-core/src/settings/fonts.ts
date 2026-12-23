import { bundledFonts } from "./appearance.js";

export interface BundledFont {
  id: string;
  name: string;
  /** CSS font-family value. */
  stack: string;
  kind: "serif" | "sans" | "mono";
}

export interface FontSize {
  id: string;
  label: string;
  px: number;
}

export function fontStackFor(family: string): string {
  // family is either a bundled font id or a raw system family name typed by the user.
  const bundled = bundledFonts().find((f) => f.id === family);
  if (bundled) return bundled.stack;
  // Treat as a system family name; quote it and add safe fallbacks.
  return `"${family}", system-ui, sans-serif`;
}
