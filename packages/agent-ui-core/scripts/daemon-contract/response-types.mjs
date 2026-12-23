const TOKEN = /\/\/[^\n]*|"(?:\\.|[^"\\])*"|[A-Za-z_]\w*|\d+|=>|->|::|\S/g;

function tokenize(source) {
  return (source.match(TOKEN) ?? []).filter((token) => !token.startsWith("//"));
}

function cursor(tokens, start) {
  let index = start;
  return {
    peek: () => tokens[index],
    next: () => tokens[index++],
    eat(token) {
      if (tokens[index] !== token) return false;
      index += 1;
      return true;
    },
    expect(token) {
      if (tokens[index] !== token) {
        throw new Error(`cannot read response schema: expected ${token}, found ${tokens[index]}`);
      }
      index += 1;
    },
  };
}

function functionStart(tokens, name) {
  const at = tokens.findIndex((token, index) => token === name && tokens[index - 1] === "fn");
  if (at < 0) throw new Error(`expected fn ${name} in the response schema source`);
  return tokens.indexOf("{", at) + 1;
}

function list(input, close, item) {
  const items = [];
  while (!input.eat(close)) {
    items.push(item());
    if (!input.eat(",")) {
      input.expect(close);
      break;
    }
  }
  return items;
}

function schemaReader(source) {
  const tokens = tokenize(source);
  const object = (required, properties) => ({ type: "object", required, properties });
  const builtins = {
    sv_str: () => ({ type: "string" }),
    sv_str_or_null: () => ({ type: ["string", "null"] }),
    sv_int: () => ({ type: "integer" }),
    sv_int_or_null: () => ({ type: ["integer", "null"] }),
    sv_bool: () => ({ type: "boolean" }),
    sv_object: object,
    cli_named: (title, required, properties) => ({ ...object(required, properties), title }),
  };

  function expression(input, locals) {
    const token = input.next();
    if (token === "&") return expression(input, locals);
    if (token.startsWith('"')) return JSON.parse(token);
    if (token === "[") return list(input, "]", () => expression(input, locals));
    if (token === "{") {
      return Object.fromEntries(
        list(input, "}", () => {
          const key = expression(input, locals);
          input.expect(":");
          return [key, expression(input, locals)];
        }),
      );
    }
    if (token === "json") {
      input.expect("!");
      input.expect("(");
      const value = expression(input, locals);
      input.expect(")");
      return value;
    }
    if (input.eat("(")) {
      const args = list(input, ")", () => expression(input, locals));
      return Object.hasOwn(builtins, token) ? builtins[token](...args) : call(token);
    }
    if (locals.has(token)) return locals.get(token);
    throw new Error(`cannot read response schema: unknown name ${token}`);
  }

  function call(name) {
    const input = cursor(tokens, functionStart(tokens, name));
    const locals = new Map();
    while (input.eat("let")) {
      const local = input.next();
      input.expect("=");
      locals.set(local, expression(input, locals));
      input.expect(";");
    }
    const value = expression(input, locals);
    input.expect("}");
    return value;
  }

  function routes(name) {
    const input = cursor(tokens, functionStart(tokens, name));
    for (const token of ["Some", "(", "match", "(", "method", ",", "path", ")", "{"]) input.expect(token);
    const found = [];
    while (!input.eat("_")) {
      const patterns = [];
      do {
        input.expect("(");
        const method = expression(input, new Map());
        input.expect(",");
        const route = expression(input, new Map());
        input.expect(")");
        patterns.push({ method: method.toUpperCase(), path: route });
      } while (input.eat("|"));
      input.expect("=>");
      const schema = expression(input, new Map());
      input.expect(",");
      found.push(...patterns.map((pattern) => ({ ...pattern, schema })));
    }
    return found;
  }

  return routes;
}

export function readRouteSchemas(source, functionName) {
  return schemaReader(source)(functionName);
}

export function renderResponseTypes(routes) {
  const declarations = new Map();

  function body(schema) {
    const required = new Set(schema.required ?? []);
    return Object.entries(schema.properties)
      .map(([key, value]) => `  ${key}${required.has(key) ? "" : "?"}: ${typeOf(value)};`)
      .join("\n");
  }

  function typeOf(schema) {
    if (schema.title) {
      const declaration = `export interface ${schema.title} {\n${body(schema)}\n}`;
      const existing = declarations.get(schema.title);
      if (existing && existing !== declaration) throw new Error(`two response schemas are named ${schema.title}`);
      declarations.set(schema.title, declaration);
      return schema.title;
    }
    if (schema.enum) return schema.enum.map((value) => JSON.stringify(value)).join(" | ");
    if (Array.isArray(schema.type)) return schema.type.map((type) => typeOf({ ...schema, type })).join(" | ");
    if (schema.type === "string" || schema.type === "boolean" || schema.type === "null") return schema.type;
    if (schema.type === "integer" || schema.type === "number") return "number";
    if (schema.type === "array") return `Array<${typeOf(schema.items)}>`;
    if (schema.type === "object" && schema.additionalProperties) {
      return `Record<string, ${typeOf(schema.additionalProperties)}>`;
    }
    throw new Error(`cannot type response schema ${JSON.stringify(schema)}`);
  }

  const entries = routes.map((route) => `  ${route.operationId}: ${typeOf(route.schema)};`);
  return [...declarations.values(), `export interface DaemonResponseByOperationId {\n${entries.join("\n")}\n}`].join("\n\n");
}
