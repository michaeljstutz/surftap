import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vite-plus/test';
import { UNLOCK_DURATIONS, normalizeTargetKey, validate } from './protocol';

const fixturesDir = resolve(dirname(fileURLToPath(import.meta.url)), '../../../protocol/fixtures');

function readFixture(name: string): Record<string, unknown> {
  return JSON.parse(readFileSync(resolve(fixturesDir, name), 'utf8')) as Record<string, unknown>;
}

describe('target-routing fixture', () => {
  const fixture = readFixture('target-routing.json');

  it('normalizes target keys like the hub', () => {
    const cases = fixture.normalizationCases as { input: string; expected: string }[];
    expect(cases.length).toBeGreaterThan(0);
    for (const { input, expected } of cases) {
      expect(normalizeTargetKey(input), JSON.stringify(input)).toBe(expected);
    }
  });

  it('sample target matches the schema', () => {
    expect(
      validate.TargetIdentity(fixture.sampleTarget),
      JSON.stringify(validate.TargetIdentity.errors),
    ).toBe(true);
  });

  it('unlock durations match the hub', () => {
    expect(fixture.unlockDurations).toEqual([...UNLOCK_DURATIONS]);
    for (const duration of UNLOCK_DURATIONS) {
      expect(validate.UnlockDuration(duration)).toBe(true);
    }
  });
});

describe('bookmark-node fixture', () => {
  const fixture = readFixture('bookmark-node.json');

  it.each(['rootBar', 'rootOther'])('%s matches the schema', (key) => {
    expect(validate.BookmarkNode(fixture[key]), JSON.stringify(validate.BookmarkNode.errors)).toBe(
      true,
    );
  });

  it('tolerates unknown keys in nested nodes, like the hub', () => {
    const node = structuredClone(fixture.rootBar) as { children: Record<string, unknown>[] };
    node.children[0]!.later = 1;
    expect(validate.BookmarkNode(node)).toBe(true);
  });
});

describe('tool arguments', () => {
  it('reject unknown keys and out-of-range values', () => {
    expect(validate.GetTreeArgs({ path: '/bar', maxDepth: 2 })).toBe(true);
    expect(validate.GetTreeArgs({ pth: '/bar' })).toBe(false);
    expect(validate.GetArgs({ ids: [] })).toBe(false);
    expect(validate.SearchArgs({ limit: 1001 })).toBe(false);
    expect(validate.SearchArgs({ kind: 'folder', limit: 5 })).toBe(true);
  });
});

describe('tool-calls fixture', () => {
  const fixture = readFixture('tool-calls.json');

  it('matches the schema', () => {
    expect(validate.HubMessage(fixture.call), JSON.stringify(validate.HubMessage.errors)).toBe(
      true,
    );
    for (const key of [
      'callResult',
      'callError',
      'callPending',
      'status',
      'snapshotPart',
      'snapshotPartLast',
      'mutationResult',
      'notEmpty',
      'batchResult',
    ]) {
      expect(
        validate.ExtensionMessage(fixture[key]),
        JSON.stringify(validate.ExtensionMessage.errors),
      ).toBe(true);
    }
    for (const key of ['snapshotSaved', 'snapshotFailed']) {
      expect(validate.HubMessage(fixture[key]), JSON.stringify(validate.HubMessage.errors)).toBe(
        true,
      );
    }
    expect(
      validate.SnapshotData(fixture.snapshotData),
      JSON.stringify(validate.SnapshotData.errors),
    ).toBe(true);
    const { result: changed } = fixture.mutationResult as { result: unknown };
    expect(validate.MutationResult(changed), JSON.stringify(validate.MutationResult.errors)).toBe(
      true,
    );
    expect(validate.BatchArgs(fixture.batchArgs), JSON.stringify(validate.BatchArgs.errors)).toBe(
      true,
    );
    const { result: batch } = fixture.batchResult as { result: unknown };
    expect(validate.BatchResult(batch), JSON.stringify(validate.BatchResult.errors)).toBe(true);
    const parts = [fixture.snapshotPart, fixture.snapshotPartLast] as { data: string }[];
    expect(JSON.parse(parts.map((part) => part.data).join(''))).toEqual(fixture.snapshotData);
    const { result } = fixture.callResult as { result: unknown };
    expect(validate.Capabilities(result), JSON.stringify(validate.Capabilities.errors)).toBe(true);
  });
});

describe('hub messages', () => {
  it('accepts a valid hello_ack', () => {
    const message = {
      type: 'hello_ack',
      protocolVersion: 2,
      hubId: 'hub_x',
      hubVersion: '0.0.0',
      hubNonce: 'AA',
      hubSig: 'AA',
    };
    expect(validate.HubMessage(message)).toBe(true);
  });

  it('bounds u32 fields like serde', () => {
    const helloAck = (protocolVersion: number) => ({
      type: 'hello_ack',
      protocolVersion,
      hubId: 'hub_x',
      hubVersion: '0.0.0',
      hubNonce: 'AA',
      hubSig: 'AA',
    });
    expect(validate.HubMessage(helloAck(4294967295))).toBe(true);
    expect(validate.HubMessage(helloAck(4294967296))).toBe(false);
    expect(validate.HubMessage(helloAck(-1))).toBe(false);
    expect(validate.HubMessage(helloAck(1.5))).toBe(false);
  });

  it('rejects unknown keys and unknown types', () => {
    expect(validate.HubMessage({ type: 'ready', targetKey: 'k', extra: 1 })).toBe(false);
    expect(validate.HubMessage({ type: 'surprise' })).toBe(false);
    expect(validate.HubMessage({ type: 'error', code: 'nope', message: 'x' })).toBe(false);
  });
});
