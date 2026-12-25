import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import {
  type BookmarkNode,
  type TargetIdentity,
  UNLOCK_DURATIONS,
  normalizeTargetKey,
} from './protocol';

const fixturesDir = resolve(dirname(fileURLToPath(import.meta.url)), '../../../protocol/fixtures');

describe('shared protocol fixtures', () => {
  it('matches target-routing.json normalization and sample target', () => {
    const fixture = JSON.parse(
      readFileSync(resolve(fixturesDir, 'target-routing.json'), 'utf8'),
    ) as {
      normalizationCases: Array<{ input: string; expected: string }>;
      sampleTarget: TargetIdentity;
      unlockDurations: string[];
    };

    for (const entry of fixture.normalizationCases) {
      expect(normalizeTargetKey(entry.input)).toBe(entry.expected);
    }

    expect(fixture.sampleTarget.slug).toBe('mac-mini/brave/main');
    expect(fixture.sampleTarget.accessMode).toBe('manual');
    expect(fixture.unlockDurations).toEqual([...UNLOCK_DURATIONS]);
  });

  it('matches bookmark-node.json normalized schema', () => {
    const fixture = JSON.parse(
      readFileSync(resolve(fixturesDir, 'bookmark-node.json'), 'utf8'),
    ) as { rootBar: BookmarkNode };

    expect(fixture.rootBar.role).toBe('bar');
    expect(fixture.rootBar.kind).toBe('folder');
    const daily = fixture.rootBar.children?.[0];
    expect(daily?.path).toBe('/bar/Daily');
    const leaf = daily?.children?.[0];
    expect(leaf?.kind).toBe('bookmark');
    expect(leaf?.url).toBe('https://example.com/');
  });
});
