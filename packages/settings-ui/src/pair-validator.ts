// Validation for a key -> value list (`useKeyValueList` `validate`): required fields and optional length limits.
// The limits and the messages are the host's. Pure; imports nothing.

export interface PairValidatorOptions {
  keyRequired: string;
  valueRequired: string;
  keyLimit?: { max: number; message: string };
  valueLimit?: { max: number; message: string };
}

/** Returns the message for the first failed check (key before value), or null to accept. */
export function createPairValidator(options: PairValidatorOptions): (key: string, value: string) => string | null {
  return (key, value) => {
    if (key.length === 0) return options.keyRequired;
    if (options.keyLimit && key.length > options.keyLimit.max) return options.keyLimit.message;
    if (value.length === 0) return options.valueRequired;
    if (options.valueLimit && value.length > options.valueLimit.max) return options.valueLimit.message;
    return null;
  };
}
