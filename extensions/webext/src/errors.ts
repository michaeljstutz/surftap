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
