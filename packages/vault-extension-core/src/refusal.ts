// The one error the rules and the ports throw: a refusal with a code. The app words the code for the person; this package
// words nothing. Pure.

export class Refusal extends Error {
  readonly code: string;

  constructor(code: string) {
    super(code);
    this.code = code;
  }
}
