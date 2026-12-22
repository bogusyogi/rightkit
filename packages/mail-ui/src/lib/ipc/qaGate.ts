/** Browser QA mode: `?qa=1` or `VITE_RIGHTKIT_QA=1`, on a Vite dev server only. The literal
 * `import.meta.env?.DEV` lets a production build drop the rest, flag name included. */
export function browserQaEnabled(): boolean {
  if (!import.meta.env?.DEV) return false;
  const search = typeof globalThis.location === "object" && globalThis.location ? globalThis.location.search : "";
  return new URLSearchParams(search).get("qa") === "1" || import.meta.env.VITE_RIGHTKIT_QA === "1";
}
