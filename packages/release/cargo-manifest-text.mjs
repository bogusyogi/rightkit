export function cargoManifestState(text) {
  let table = "";
  let hasPackage = false;
  let unpublished = false;
  for (const line of String(text).split(/\r?\n/)) {
    const header = /^\s*\[\[?([^\]]+)\]\]?\s*(?:#.*)?$/.exec(line);
    if (header) {
      table = header[1].trim();
      if (table === "package") hasPackage = true;
      continue;
    }
    if (table === "package" && /^\s*publish\s*=\s*(?:false\b|\[\s*\])/.test(line)) unpublished = true;
  }
  return { hasPackage, unpublished };
}
