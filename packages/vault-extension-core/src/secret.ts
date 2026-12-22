// A value that must not reach a log, a JSON dump or a string conversion by accident. The text sits in a private field, so
// `String()` and `JSON.stringify()` show a marker and it is not among the object's own keys. `reveal()` is the only way out,
// and only the code that delivers the value to the app calls it.

export class Secret {
  readonly #value: string;

  constructor(value: string) {
    this.#value = value;
  }

  // The plain text. Call only at the point of delivery; never store the result anywhere a log could read it.
  reveal(): string {
    return this.#value;
  }

  toString(): string {
    return "[secret]";
  }

  toJSON(): string {
    return "[secret]";
  }
}
