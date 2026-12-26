import type { ToolErrorCode } from './protocol';

/** A failure the extension reports to the hub with a stable `code`. */
export class ToolError extends Error {
  constructor(
    readonly code: ToolErrorCode,
    message: string,
  ) {
    super(message);
  }
}

export class InvalidArgs extends ToolError {
  constructor(message: string) {
    super('invalid_args', message);
  }
}

export interface Validator<T> {
  (data: unknown): data is T;
  errors?: { instancePath: string; message?: string }[] | null;
}

/** `args` checked against a generated validator, or `InvalidArgs`. */
export function parse<T>(validator: Validator<T>, args: unknown): T {
  if (!validator(args)) {
    const detail = validator.errors
      ?.map((error) => `${error.instancePath || 'arguments'} ${error.message ?? 'invalid'}`)
      .join('; ');
    throw new InvalidArgs(detail ?? 'invalid arguments');
  }
  return args;
}
