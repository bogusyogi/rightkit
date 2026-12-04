export class CliError extends Error {
  constructor(message, exitCode = 2) {
    super(message);
    this.exitCode = exitCode;
  }
}

export function usageError(message) {
  return new CliError(message, 64);
}

export class Report {
  constructor() {
    this.out = [];
    this.err = [];
    this.code = 0;
  }

  outLine(line) {
    this.out.push(line);
  }

  errLine(line) {
    this.err.push(line);
  }

  fail() {
    this.code = 1;
  }

  flush(stdout, stderr) {
    if (this.err.length) stderr.write(`${this.err.join("\n")}\n`);
    if (this.out.length) stdout.write(`${this.out.join("\n")}\n`);
    return this.code;
  }
}
