import fs from "node:fs";
import path from "node:path";

/** The text of a daemon barrel and of every module it re-exports with `export * from "./..."`. */
export function readDaemonBarrel(entry, seen = new Set()) {
  const resolved = path.resolve(entry);
  if (seen.has(resolved)) return "";
  seen.add(resolved);
  const text = fs.readFileSync(resolved, "utf8").replace(/\r\n/g, "\n");
  const nested = [...text.matchAll(/export\s+\*\s+from\s+"(\.[^"]+)\.js"/g)].map(([, module]) =>
    readDaemonBarrel(path.join(path.dirname(resolved), `${module}.ts`), seen),
  );
  return [text, ...nested].join("\n");
}

/** Index of the delimiter that closes the one at `start`, skipping strings and comments; -1 when unterminated. */
function closingIndex(source, start, open, close) {
  let depth = 0;
  for (let index = start; index < source.length; index += 1) {
    const char = source[index];
    const next = source[index + 1];
    if (char === "/" && next === "/") {
      const end = source.indexOf("\n", index);
      index = end === -1 ? source.length : end;
    } else if (char === "/" && next === "*") {
      const end = source.indexOf("*/", index + 2);
      index = end === -1 ? source.length : end + 1;
    } else if (char === '"' || char === "'" || char === "`") {
      for (index += 1; index < source.length && source[index] !== char; index += 1) {
        if (source[index] === "\\") index += 1;
      }
    } else if (char === open) {
      depth += 1;
    } else if (char === close) {
      depth -= 1;
      if (depth === 0) return index;
    }
  }
  return -1;
}

const exportedSignature = (name) => new RegExp(`export\\s+async\\s+function\\s+${name}\\s*(?:<[^>(]*>)?\\s*\\(`);

/** The body of an exported async function, without its braces; null when there is none. */
export function exportedFunctionBody(source, name) {
  const match = exportedSignature(name).exec(source);
  if (!match) return null;
  const paramsEnd = closingIndex(source, match.index + match[0].length - 1, "(", ")");
  if (paramsEnd === -1) return null;
  let angles = 0;
  for (let index = paramsEnd + 1; index < source.length; index += 1) {
    const char = source[index];
    if (char === "<") angles += 1;
    else if (char === ">" && source[index - 1] !== "=" && angles > 0) angles -= 1;
    else if (char === "{") {
      const end = closingIndex(source, index, "{", "}");
      if (end === -1) return null;
      // A brace inside the return type is followed by more type; the body's is not.
      if (angles === 0 && !/^\s*[{|&[]/.test(source.slice(end + 1))) return source.slice(index + 1, end);
      index = end;
    }
  }
  return null;
}

/**
 * One line for each helper that does not send its published operation through `requestDaemonApi`,
 * or that builds its own request.
 */
export function helperRouteProblems(daemonSource, generatedSource, { required, optional = [] }) {
  const published = new Set([...generatedSource.matchAll(/"operationId":\s*"([^"]+)"/g)].map(([, id]) => id));
  const rows = [
    ...required,
    ...optional.filter(([helper, operation]) => published.has(operation) && exportedSignature(helper).test(daemonSource)),
  ];
  const problems = [];
  for (const [helper, operations] of rows) {
    const body = exportedFunctionBody(daemonSource, helper);
    for (const operation of [operations].flat()) {
      if (!published.has(operation)) problems.push(`Generated daemon OpenAPI client is missing ${operation}.`);
      if (body !== null && !new RegExp(`\\brequestDaemonApi\\s*(?:<|\\()[\\s\\S]*"${operation}"`).test(body)) {
        problems.push(`${helper} must use requestDaemonApi with ${operation}.`);
      }
    }
    if (body === null) problems.push(`Missing exported daemon helper ${helper}.`);
    else {
      if (/\bfetch\s*\(/.test(body)) problems.push(`${helper} must not hand-construct direct fetch calls.`);
      if (/new\s+URL\s*\(/.test(body)) problems.push(`${helper} must not hand-construct a URL.`);
    }
  }
  return problems;
}

/** What breaks the rule that only the event stream fetches by itself, and sends its token in a header. */
export function eventStreamProblems(daemonSource) {
  const stream = /export\s+function\s+openEventStream\s*\([\s\S]*?\n\}/m.exec(daemonSource)?.[0];
  if (!stream) return ["Missing openEventStream SSE helper."];
  const problems = [];
  if (/\bfetch\s*\(/.test(daemonSource.replace(stream, ""))) {
    problems.push("The daemon client must not use direct fetch outside openEventStream; add the route to the manifest/OpenAPI contract and call requestDaemonApi.");
  }
  if (!/\bheaders:\s*tokenHeaders/.test(stream)) {
    problems.push("openEventStream must send token via Authorization: Bearer header, not URL query param.");
  }
  if (/\bsearchParams\.set\s*\(\s*['"]access_token['"]/.test(stream)) {
    problems.push("openEventStream must not put the token in the URL query string.");
  }
  return problems;
}
