#!/usr/bin/env node
// Validate JSON files against a JSON Schema (a draft-07 subset), with no dependency. Ported from an app's script.
//
//   right-release schema-check <schema.json> <instance.json> [<instance2.json> ...]
//
// Supported keywords: type, required, properties, additionalProperties, items, enum, const, pattern, minLength,
// minItems, $ref (local "#/definitions/..."; its siblings are ignored), allOf, if/then/else, not. Unknown keywords
// are ignored. Exit 0 when every instance validates, 1 when one does not, 2 on bad usage.
import { readFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import { invokedDirectly } from "./invoked-directly.mjs";

const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const typeName = (value) => (value === null ? "null" : Array.isArray(value) ? "array" : typeof value);

function typeOk(value, expected) {
  if (expected === "integer") return Number.isInteger(value);
  if (["number", "string", "boolean", "object", "array", "null"].includes(expected)) return typeName(value) === expected;
  throw new Error(`unsupported schema type: ${JSON.stringify(expected)}`);
}

/** The problems with `instance`, empty when it validates. Throws on a schema this subset cannot read. */
export function validate(instance, schema, root = schema, at = "$") {
  const errors = [];
  if (!isObject(schema)) return errors;

  if (Object.hasOwn(schema, "$ref")) {
    const ref = schema.$ref;
    if (!ref.startsWith("#/")) throw new Error(`unsupported $ref: ${ref}`);
    let node = root;
    for (const part of ref.slice(2).split("/")) {
      if (!isObject(node) || !Object.hasOwn(node, part)) throw new Error(`unresolved $ref: ${ref}`);
      node = node[part];
    }
    return validate(instance, node, root, at);
  }

  if (Object.hasOwn(schema, "const") && !isDeepStrictEqual(instance, schema.const)) {
    errors.push(`${at}: expected const ${JSON.stringify(schema.const)}, got ${JSON.stringify(instance)}`);
  }
  if (schema.enum && !schema.enum.some((allowed) => isDeepStrictEqual(instance, allowed))) {
    errors.push(`${at}: ${JSON.stringify(instance)} not in enum ${JSON.stringify(schema.enum)}`);
  }
  if (Object.hasOwn(schema, "not") && validate(instance, schema.not, root, at).length === 0) {
    errors.push(`${at}: value ${JSON.stringify(instance)} matches a forbidden 'not' schema`);
  }
  if (Object.hasOwn(schema, "type")) {
    if (![].concat(schema.type).some((expected) => typeOk(instance, expected))) {
      errors.push(`${at}: expected type ${JSON.stringify(schema.type)}, got ${typeName(instance)}`);
      return errors;
    }
  }

  if (typeof instance === "string") {
    if (Object.hasOwn(schema, "pattern") && !new RegExp(schema.pattern).test(instance)) {
      errors.push(`${at}: ${JSON.stringify(instance)} does not match pattern ${JSON.stringify(schema.pattern)}`);
    }
    if (Object.hasOwn(schema, "minLength") && [...instance].length < schema.minLength) errors.push(`${at}: shorter than minLength ${schema.minLength}`);
  }

  if (Array.isArray(instance)) {
    if (Object.hasOwn(schema, "minItems") && instance.length < schema.minItems) errors.push(`${at}: fewer than ${schema.minItems} items`);
    if (isObject(schema.items)) instance.forEach((item, index) => errors.push(...validate(item, schema.items, root, `${at}[${index}]`)));
  }

  if (isObject(instance)) {
    for (const key of schema.required ?? []) if (!Object.hasOwn(instance, key)) errors.push(`${at}: missing required property ${JSON.stringify(key)}`);
    const properties = schema.properties ?? {};
    if (schema.additionalProperties === false) {
      for (const key of Object.keys(instance).filter((key) => !Object.hasOwn(properties, key)).sort()) errors.push(`${at}: unknown property ${JSON.stringify(key)}`);
    }
    for (const [key, sub] of Object.entries(properties)) if (Object.hasOwn(instance, key)) errors.push(...validate(instance[key], sub, root, `${at}.${key}`));
  }

  for (const sub of schema.allOf ?? []) errors.push(...validate(instance, sub, root, at));

  if (Object.hasOwn(schema, "if")) {
    const branch = validate(instance, schema.if, root, at).length ? schema.else : schema.then;
    if (branch) errors.push(...validate(instance, branch, root, at));
  }
  return errors;
}

const USAGE = "usage: right-release schema-check <schema.json> <instance.json> [<instance2.json> ...]";

export function main(argv, { log = console.log, error = console.error } = {}) {
  const [schemaPath, ...instances] = argv;
  if (!schemaPath || instances.length === 0) {
    error(USAGE);
    return 2;
  }
  const read = (file) => JSON.parse(readFileSync(file, "utf8"));
  try {
    const schema = read(schemaPath);
    let failed = false;
    for (const file of instances) {
      const errors = validate(read(file), schema);
      if (errors.length === 0) {
        log(`OK   ${file}`);
        continue;
      }
      failed = true;
      error(`FAIL ${file}`);
      for (const problem of errors) error(`  ${problem}`);
    }
    return failed ? 1 : 0;
  } catch (problem) {
    error(`schema-check: ${problem.message}`);
    return 1;
  }
}

if (invokedDirectly(import.meta.url)) process.exit(main(process.argv.slice(2)));
