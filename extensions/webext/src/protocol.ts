// Wire types and validators are generated from the Rust protocol crate; see
// `mise run protocol:generate`.
import type { UnlockDuration } from './generated/protocol';

export type * from './generated/protocol';
export * as validate from './generated/validators.js';

export const PROTOCOL_VERSION = 1;

export const UNLOCK_DURATIONS = [
  '1m',
  '5m',
  '10m',
  '30m',
  '1h',
] as const satisfies readonly UnlockDuration[];

/**
 * Removes ASCII whitespace, `-`, and `_`, then lowercases ASCII letters.
 * Non-ASCII characters pass through unchanged. Must match
 * `normalize_target_key` in `hub/crates/surftap-protocol/src/lib.rs`; Unicode
 * case folding differs between Rust and JavaScript, so neither side applies it.
 */
export function normalizeTargetKey(input: string): string {
  return input.replace(/[ \t\n\f\r_-]/g, '').replace(/[A-Z]/g, (c) => c.toLowerCase());
}
