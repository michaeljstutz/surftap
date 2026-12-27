// Approval prompts: calls held until the user decides in the popup. Prompts
// live in the background worker and end with the hub connection.
import type { ToolCall } from './connection';
import { ToolError } from './errors';
import type { Capability, UnlockDuration } from './protocol';

export const PROMPT_TTL_MS = 10 * 60_000;
export const MAX_PROMPTS = 5;
/** What the waiting prompts may hold together, as JSON: they are kept in
 * session storage for the popup, which allows 10 MiB in all. */
export const MAX_PROMPT_BYTES = 8 << 20;
const MAX_TARGET_LINES = 10;
const MAX_LINE_CHARS = 120;

/** The size of a change big enough that the user must confirm it. */
export interface LargeChange {
  operations: number;
  create: number;
  update: number;
  move: number;
  delete: number;
  /** Items the deletes remove, everything inside deleted folders included. */
  removed: number;
}

/** One batch operation as the approval card shows it. */
export interface BatchLine {
  op: string;
  /** Each argument and its full value, in the order given. */
  fields: { key: string; value: string; /** A URL's origin. */ site?: string }[];
}

/** What the popup shows on an approval card. */
export interface PromptInfo {
  requestId: string;
  /** The MCP token's name. */
  caller: string;
  tool: string;
  /** Everything the call needs, least to most sensitive; an unlock from
   * the card covers these unless it includes the others too. */
  capabilities: Capability[];
  /** One line per argument, shortened; for a batch, its counts. */
  targets: string[];
  /** For a batch: every operation with its values in full, so the user can
   * read all of them before approving. */
  operations?: BatchLine[];
  /** Set when approving needs a second, confirming click. */
  large?: LargeChange;
  /** SHA-256 of the tool and its arguments, hex; empty until computed. */
  digest: string;
  expiresAt: number;
}

export interface Approval {
  /** Also open an unlock window this long. */
  unlock?: UnlockDuration;
  /** The window covers every gated capability, not just this request's. */
  includeOthers?: boolean;
  /** The user confirmed a large change; required to approve one. */
  confirmed?: boolean;
}

export type Decision = { type: 'deny' } | ({ type: 'approve' } & Approval);

export interface Prompt {
  info: PromptInfo;
  /** Settles with the approved call's result, or rejects with a ToolError. */
  outcome: Promise<unknown>;
}

interface Entry extends Prompt {
  key: string;
  /** The size of `info` as JSON. */
  bytes: number;
  /** Ends the prompt with a decision or an error; later calls do nothing. */
  settle(outcome: Decision | ToolError): void;
}

/** JSON with sorted object keys, so equal arguments give equal text. */
export function canonicalJson(value: unknown): string {
  if (Array.isArray(value)) {
    return `[${value.map(canonicalJson).join(',')}]`;
  }
  if (value !== null && typeof value === 'object') {
    const entries = Object.entries(value)
      .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
      .map(([key, v]) => `${JSON.stringify(key)}:${canonicalJson(v)}`);
    return `{${entries.join(',')}}`;
  }
  return JSON.stringify(value);
}

function shorten(text: string): string {
  return text.length > MAX_LINE_CHARS
    ? `${text.slice(0, MAX_LINE_CHARS - 1).toWellFormed()}…`
    : text;
}

/** One line per argument, at most ten. */
export function describeTargets(args: unknown): string[] {
  if (args === null || typeof args !== 'object' || Array.isArray(args)) {
    return [];
  }
  const lines = Object.entries(args)
    .filter(([, value]) => value !== null && value !== undefined)
    .map(([key, value]) =>
      shorten(`${key}: ${typeof value === 'string' ? value : JSON.stringify(value)}`),
    );
  return lines.length > MAX_TARGET_LINES
    ? [...lines.slice(0, MAX_TARGET_LINES), `and ${lines.length - MAX_TARGET_LINES} more`]
    : lines;
}

/** A batch's counts and options, and every operation with its values in
 * full, so no operation or part of a value hides behind another. */
export function describeBatch(args: unknown): { targets: string[]; operations: BatchLine[] } {
  const {
    operations = [],
    dryRun,
    stopOnError,
  } = (args ?? {}) as {
    operations?: Record<string, unknown>[];
    dryRun?: boolean | null;
    stopOnError?: boolean | null;
  };
  const counts = (['create', 'update', 'move', 'delete'] as const)
    .map((kind) => [kind, operations.filter((op) => op.op === kind).length] as const)
    .filter(([, n]) => n > 0)
    .map(([kind, n]) => `${n.toLocaleString()} ${kind}`);
  const targets = [
    `${operations.length.toLocaleString()} operation${operations.length === 1 ? '' : 's'}: ${counts.join(', ')}`,
  ];
  if (dryRun) {
    targets.push('dry run: changes nothing');
  }
  if (stopOnError === false) {
    targets.push('keeps going after a failure');
  }
  const field = (key: string, v: unknown): BatchLine['fields'][number] => {
    const value = typeof v === 'string' ? v : JSON.stringify(v);
    const site = key === 'url' ? URL.parse(value)?.origin : undefined;
    return site && site !== 'null' ? { key, value, site } : { key, value };
  };
  return {
    targets,
    operations: operations.map((op) => ({
      op: String(op.op),
      fields: Object.entries(op)
        .filter(([key, v]) => key !== 'op' && v !== null && v !== undefined)
        .map(([key, v]) => field(key, v)),
    })),
  };
}

async function sha256Hex(text: string): Promise<string> {
  const hash = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text));
  return Array.from(new Uint8Array(hash), (b) => b.toString(16).padStart(2, '0')).join('');
}

const expired = () => new ToolError('expired', 'nobody approved this request within 10 minutes');

export class Prompts {
  private readonly entries = new Map<string, Entry>();
  private generation = 0;
  private cancelled: ToolError | undefined;

  constructor(
    private readonly changed: (prompts: PromptInfo[]) => void,
    private readonly now: () => number = Date.now,
  ) {}

  list(): PromptInfo[] {
    return [...this.entries.values()].map((entry) => entry.info);
  }

  /**
   * Changes with every `cancelAll`. Take it before the gate check that leads
   * to `request`, so a cancel during that check also covers this call.
   */
  epoch(): number {
    return this.generation;
  }

  /**
   * Asks the user about `call`. An identical call from the same token joins
   * the open prompt, so the call runs once and both get its answer.
   * `execute` runs the call after approval. Throws if `cancelAll` ran since
   * `epoch` was taken. With `large`, approving needs `confirmed`.
   */
  request(
    call: ToolCall,
    capabilities: Capability[],
    epoch: number,
    execute: (approval: Approval) => Promise<unknown>,
    large?: LargeChange,
  ): Prompt {
    if (epoch !== this.generation) {
      throw this.cancelled ?? expired();
    }
    for (const entry of this.entries.values()) {
      this.overdue(entry);
    }
    const body = canonicalJson({ tool: call.tool, args: call.args });
    const key = `${call.callerId}\n${body}`;
    const open = [...this.entries.values()].find((entry) => entry.key === key);
    if (open) {
      return open;
    }
    if (this.entries.size >= MAX_PROMPTS) {
      throw new ToolError(
        'too_many_pending',
        `the browser already has ${MAX_PROMPTS} requests waiting for approval; wait for the user to decide`,
      );
    }
    const requestId = crypto.randomUUID();
    const info: PromptInfo = {
      requestId,
      caller: call.caller,
      tool: call.tool,
      capabilities,
      ...(call.tool === 'bookmarks_batch'
        ? describeBatch(call.args)
        : { targets: describeTargets(call.args) }),
      ...(large && { large }),
      digest: '',
      expiresAt: this.now() + PROMPT_TTL_MS,
    };
    // The digest added later is a fixed 64 characters.
    const bytes = new TextEncoder().encode(JSON.stringify(info)).length + 64;
    const held = [...this.entries.values()].reduce((sum, entry) => sum + entry.bytes, 0);
    if (held + bytes > MAX_PROMPT_BYTES) {
      throw new ToolError(
        'too_many_pending',
        `the requests waiting for approval would hold more than ${MAX_PROMPT_BYTES >> 20} MiB, more than the browser can show; wait for the user to decide, or split the request`,
      );
    }
    let settle!: (decision: Decision | ToolError) => void;
    const decision = new Promise<Decision>((resolve, reject) => {
      settle = (d) => {
        if (!this.entries.delete(requestId)) {
          return;
        }
        clearTimeout(timer);
        this.emit();
        if (d instanceof ToolError) {
          reject(d);
        } else {
          resolve(d);
        }
      };
    });
    // The deadline is also checked on use, in case the timer runs late.
    const timer = setTimeout(() => settle(expired()), PROMPT_TTL_MS);
    const outcome = decision.then((d) => {
      if (d.type === 'deny') {
        throw new ToolError('denied', 'the user denied this request');
      }
      return execute(d);
    });
    // Callers await `outcome`; this keeps an unwatched rejection quiet.
    outcome.catch(() => {});
    const entry: Entry = {
      key,
      bytes,
      info,
      outcome,
      settle,
    };
    this.entries.set(requestId, entry);
    this.emit();
    void sha256Hex(body).then((digest) => {
      entry.info = { ...entry.info, digest };
      if (this.entries.has(requestId)) {
        this.emit();
      }
    });
    return entry;
  }

  /** Applies the user's decision; false if the prompt is gone or overdue,
   * or approves a large change without confirming it. */
  decide(requestId: string, decision: Decision): boolean {
    const entry = this.entries.get(requestId);
    if (!entry || this.overdue(entry)) {
      return false;
    }
    if (decision.type === 'approve' && entry.info.large && !decision.confirmed) {
      return false;
    }
    entry.settle(decision);
    return true;
  }

  /**
   * Ends every open prompt, and any about to open, e.g. on Pause or when
   * the connection closes.
   */
  cancelAll(error: ToolError): void {
    this.generation++;
    this.cancelled = error;
    for (const entry of this.entries.values()) {
      entry.settle(error);
    }
  }

  /** Expires `entry` now if its deadline passed. */
  private overdue(entry: Entry): boolean {
    if (this.now() < entry.info.expiresAt) {
      return false;
    }
    entry.settle(expired());
    return true;
  }

  private emit(): void {
    this.changed(this.list());
  }
}
