export type RootRole = 'bar' | 'other' | 'menu' | 'mobile';

export type BookmarkKind = 'bookmark' | 'folder' | 'separator';

export interface BookmarkNode {
  id: string;
  parentId: string | null;
  index: number;
  kind: BookmarkKind;
  title: string;
  url?: string;
  role?: RootRole;
  path: string;
  dateAdded?: string;
  childCount?: number;
  children?: BookmarkNode[];
}

export type AccessMode = 'off' | 'manual' | 'pre-accept' | 'auto-accept';

export const UNLOCK_DURATIONS = ['1m', '5m', '10m', '30m', '1h'] as const;
export type UnlockDuration = (typeof UNLOCK_DURATIONS)[number];

export interface TargetIdentity {
  instanceId: string;
  machine: string;
  browser: string;
  profile: string;
  slug: string;
  displayName: string;
  aliases: string[];
  accessMode: AccessMode;
  capabilities: string[];
}

/**
 * Removes ASCII whitespace, `-`, and `_`, then lowercases ASCII letters.
 * Non-ASCII characters pass through unchanged. Must match
 * `normalize_target_key` in `hub/crates/surftap-protocol/src/lib.rs`; Unicode
 * case folding differs between Rust and JavaScript, so neither side applies it.
 */
export function normalizeTargetKey(input: string): string {
  return input.replace(/[ \t\n\f\r_-]/g, '').replace(/[A-Z]/g, (c) => c.toLowerCase());
}
