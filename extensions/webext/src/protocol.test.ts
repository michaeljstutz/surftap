import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vite-plus/test';
import {
  type AccessMode,
  type BookmarkKind,
  type BookmarkNode,
  type RootRole,
  type TargetIdentity,
  UNLOCK_DURATIONS,
  normalizeTargetKey,
} from './protocol';

const fixturesDir = resolve(dirname(fileURLToPath(import.meta.url)), '../../../protocol/fixtures');

function readFixture(name: string): Record<string, unknown> {
  return JSON.parse(readFileSync(resolve(fixturesDir, name), 'utf8')) as Record<string, unknown>;
}

// Runtime shape checks tied to the TypeScript types. Each `Shape<T>` must list
// a guard for every key of T, and each guard's predicate type must match that
// key's declared type, so changing an interface without updating its shape
// fails type checking, and fixture drift fails these tests (as in Rust).
type Guard<T> = (value: unknown) => value is T;
type Shape<T> = { [K in keyof T]-?: Guard<T[K]> };

const isString: Guard<string> = (v): v is string => typeof v === 'string';
const isNumber: Guard<number> = (v): v is number => typeof v === 'number';
const oneOf =
  <T extends string>(...values: readonly T[]): Guard<T> =>
  (v): v is T =>
    typeof v === 'string' && (values as readonly string[]).includes(v);
const optional =
  <T>(guard: Guard<T>): Guard<T | undefined> =>
  (v): v is T | undefined =>
    v === undefined || guard(v);
const nullable =
  <T>(guard: Guard<T>): Guard<T | null> =>
  (v): v is T | null =>
    v === null || guard(v);
const arrayOf =
  <T>(guard: Guard<T>): Guard<T[]> =>
  (v): v is T[] =>
    Array.isArray(v) && v.every(guard);

function matchesShape<T>(value: unknown, shape: Shape<T>, path: string): value is T {
  expect(typeof value === 'object' && value !== null, `${path} is an object`).toBe(true);
  const record = value as Record<string, unknown>;
  for (const key of Object.keys(record)) {
    expect(Object.keys(shape), `${path} has unexpected key ${key}`).toContain(key);
  }
  for (const [key, guard] of Object.entries(shape) as [string, Guard<unknown>][]) {
    expect(guard(record[key]), `${path}.${key} has the declared type`).toBe(true);
  }
  return true;
}

const targetShape: Shape<TargetIdentity> = {
  instanceId: isString,
  machine: isString,
  browser: isString,
  profile: isString,
  slug: isString,
  displayName: isString,
  aliases: arrayOf(isString),
  accessMode: oneOf<AccessMode>('off', 'manual', 'pre-accept', 'auto-accept'),
  capabilities: arrayOf(isString),
};

const isBookmarkNode: Guard<BookmarkNode> = (v): v is BookmarkNode =>
  matchesShape(v, bookmarkShape, 'node');

const bookmarkShape: Shape<BookmarkNode> = {
  id: isString,
  parentId: nullable(isString),
  index: isNumber,
  kind: oneOf<BookmarkKind>('bookmark', 'folder', 'separator'),
  title: isString,
  url: optional(isString),
  role: optional(oneOf<RootRole>('bar', 'other', 'menu', 'mobile')),
  path: isString,
  dateAdded: optional(isString),
  childCount: optional(isNumber),
  children: optional(arrayOf(isBookmarkNode)),
};

const normCaseShape: Shape<{ input: string; expected: string }> = {
  input: isString,
  expected: isString,
};

describe('shared protocol fixtures', () => {
  const routing = readFixture('target-routing.json');
  const bookmarks = readFixture('bookmark-node.json');

  it('has only the expected top-level keys', () => {
    expect(Object.keys(routing).sort()).toEqual([
      'normalizationCases',
      'sampleTarget',
      'unlockDurations',
    ]);
    expect(Object.keys(bookmarks).sort()).toEqual(['rootBar', 'rootOther']);
  });

  it('normalizes target keys like the hub', () => {
    expect(Array.isArray(routing.normalizationCases)).toBe(true);
    for (const [i, entry] of (routing.normalizationCases as unknown[]).entries()) {
      if (matchesShape(entry, normCaseShape, `normalizationCases[${i}]`)) {
        expect(normalizeTargetKey(entry.input), JSON.stringify(entry.input)).toBe(entry.expected);
      }
    }
  });

  it('matches the sample target shape', () => {
    if (matchesShape(routing.sampleTarget, targetShape, 'sampleTarget')) {
      expect(routing.sampleTarget.slug).toBe('mac-mini/brave/main');
      expect(routing.sampleTarget.accessMode).toBe('manual');
    }
  });

  it('matches the unlock durations', () => {
    expect(routing.unlockDurations).toEqual([...UNLOCK_DURATIONS]);
  });

  it('matches the bookmark node shape', () => {
    expect(isBookmarkNode(bookmarks.rootBar)).toBe(true);
    expect(isBookmarkNode(bookmarks.rootOther)).toBe(true);
    const rootBar = bookmarks.rootBar as BookmarkNode;
    const rootOther = bookmarks.rootOther as BookmarkNode;
    expect(rootBar.role).toBe('bar');
    expect(rootOther.role).toBe('other');
    const leaf = rootBar.children?.[0]?.children?.[0];
    expect(leaf?.kind).toBe('bookmark');
    expect(leaf?.path).toBe('/bar/Daily/Example');
  });
});
