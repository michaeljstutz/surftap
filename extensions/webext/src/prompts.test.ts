import { afterEach, describe, expect, it, vi } from 'vite-plus/test';
import type { ToolCall } from './connection';
import { ToolError } from './errors';
import {
  canonicalJson,
  describeBatch,
  describeTargets,
  MAX_PROMPTS,
  PROMPT_TTL_MS,
  Prompts,
  type PromptInfo,
} from './prompts';

const call = (
  args: unknown,
  caller = 'agent',
  tool = 'bookmarks_get',
  callerId = `tok_${caller}`,
): ToolCall => ({
  type: 'call',
  callId: 1,
  tool,
  caller,
  callerId,
  args,
});

function setup() {
  const changes: PromptInfo[][] = [];
  const prompts = new Prompts((list) => changes.push(list));
  const runs: unknown[] = [];
  const request = (c: ToolCall, epoch = prompts.epoch()) =>
    prompts.request(c, ['read'], epoch, async (approval) => {
      runs.push(approval);
      return 'done';
    });
  return { prompts, changes, runs, request };
}

describe('canonicalJson', () => {
  it('sorts object keys at every depth', () => {
    expect(canonicalJson({ b: [{ d: 1, c: 2 }], a: 'x' })).toBe('{"a":"x","b":[{"c":2,"d":1}]}');
    expect(canonicalJson({ b: 1, a: 2 })).toBe(canonicalJson({ a: 2, b: 1 }));
  });
});

describe('describeTargets', () => {
  it('lists arguments one per line, shortened', () => {
    expect(describeTargets({ ids: ['1', '2'], query: 'rust', parentId: null })).toEqual([
      'ids: ["1","2"]',
      'query: rust',
    ]);
    const [line] = describeTargets({ query: 'x'.repeat(500) });
    expect(line).toHaveLength(120);
    expect(line!.endsWith('…')).toBe(true);
    expect(describeTargets('not an object')).toEqual([]);
  });

  it('keeps at most ten lines', () => {
    const args = Object.fromEntries(Array.from({ length: 13 }, (_, i) => [`k${i}`, i]));
    const lines = describeTargets(args);
    expect(lines).toHaveLength(11);
    expect(lines.at(-1)).toBe('and 3 more');
  });
});

describe('describeBatch', () => {
  it('counts every batch and lists each operation with its values in full', () => {
    const long = `https://docs.rs/${'x'.repeat(200)}`;
    const { targets, operations } = describeBatch({
      operations: [
        { op: 'update', id: '5', title: 'Rust, url: https://fake.test/' },
        { op: 'update', id: '7', url: `${long}?to=a` },
        { op: 'update', id: '8', url: `${long}?to=b` },
        { op: 'delete', id: '6', recursive: true },
      ],
      stopOnError: false,
    });
    expect(targets).toEqual(['4 operations: 3 update, 1 delete', 'keeps going after a failure']);
    expect(operations).toEqual([
      // A title cannot pass for another field.
      {
        op: 'update',
        fields: [
          { key: 'id', value: '5' },
          { key: 'title', value: 'Rust, url: https://fake.test/' },
        ],
      },
      // URLs differing past any preview stay apart, with their site shown.
      {
        op: 'update',
        fields: [
          { key: 'id', value: '7' },
          { key: 'url', value: `${long}?to=a`, site: 'https://docs.rs' },
        ],
      },
      {
        op: 'update',
        fields: [
          { key: 'id', value: '8' },
          { key: 'url', value: `${long}?to=b`, site: 'https://docs.rs' },
        ],
      },
      {
        op: 'delete',
        fields: [
          { key: 'id', value: '6' },
          { key: 'recursive', value: 'true' },
        ],
      },
    ]);
    expect(describeBatch({ operations: [], dryRun: true }).targets).toEqual([
      '0 operations: ',
      'dry run: changes nothing',
    ]);
  });
});

describe('Prompts', () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it('shows a prompt with its digest and runs it once approved', async () => {
    const { prompts, changes, runs, request } = setup();
    const prompt = request(call({ ids: ['5'] }));
    expect(prompt.info).toMatchObject({
      caller: 'agent',
      tool: 'bookmarks_get',
      capabilities: ['read'],
      targets: ['ids: ["5"]'],
      digest: '',
    });
    await vi.waitFor(() => expect(prompts.list()[0]!.digest).toMatch(/^[0-9a-f]{64}$/));
    expect(prompts.decide(prompt.info.requestId, { type: 'approve', unlock: '5m' })).toBe(true);
    expect(await prompt.outcome).toBe('done');
    expect(runs).toEqual([{ type: 'approve', unlock: '5m' }]);
    expect(changes.at(-1)).toEqual([]);
    expect(prompts.decide(prompt.info.requestId, { type: 'deny' })).toBe(false);
  });

  it('joins identical requests from the same caller only', async () => {
    const { prompts, request } = setup();
    const first = request(call({ a: 1, b: 2 }));
    expect(request(call({ b: 2, a: 1 }))).toBe(first);
    expect(request(call({ a: 1, b: 2 }, 'other'))).not.toBe(first);
    expect(request(call({ a: 1, b: 2 }, 'agent', 'bookmarks_search'))).not.toBe(first);
    // A later token that reuses the name is a different caller.
    expect(request(call({ a: 1, b: 2 }, 'agent', 'bookmarks_get', 'tok_new'))).not.toBe(first);
    expect(prompts.list()).toHaveLength(4);
  });

  it('rejects denied requests without running them', async () => {
    const { prompts, runs, request } = setup();
    const prompt = request(call({}));
    prompts.decide(prompt.info.requestId, { type: 'deny' });
    await expect(prompt.outcome).rejects.toMatchObject({ code: 'denied' });
    expect(runs).toEqual([]);
  });

  it('expires prompts nobody answers', async () => {
    vi.useFakeTimers();
    const { prompts, request } = setup();
    const prompt = request(call({}));
    expect(prompt.info.expiresAt).toBe(Date.now() + PROMPT_TTL_MS);
    vi.advanceTimersByTime(PROMPT_TTL_MS);
    await expect(prompt.outcome).rejects.toMatchObject({ code: 'expired' });
    expect(prompts.list()).toEqual([]);
  });

  it('expires overdue prompts on use even if the timer has not run', async () => {
    let now = 1_000;
    const prompts = new Prompts(
      () => {},
      () => now,
    );
    const run = async () => 'done';
    const first = prompts.request(call({}), ['read'], prompts.epoch(), run);
    now += PROMPT_TTL_MS;
    const second = prompts.request(call({}), ['read'], prompts.epoch(), run);
    expect(second).not.toBe(first);
    await expect(first.outcome).rejects.toMatchObject({ code: 'expired' });
    now += PROMPT_TTL_MS;
    expect(prompts.decide(second.info.requestId, { type: 'approve' })).toBe(false);
    await expect(second.outcome).rejects.toMatchObject({ code: 'expired' });
    expect(prompts.list()).toEqual([]);
  });

  it('frees the slots of overdue prompts before counting', async () => {
    let now = 1_000;
    const prompts = new Prompts(
      () => {},
      () => now,
    );
    const run = async () => 'done';
    const old = Array.from({ length: MAX_PROMPTS }, (_, i) =>
      prompts.request(call({ i }), ['read'], prompts.epoch(), run),
    );
    now += PROMPT_TTL_MS;
    expect(prompts.request(call({ i: 'new' }), ['read'], prompts.epoch(), run)).toBeDefined();
    expect(prompts.list()).toHaveLength(1);
    for (const prompt of old) {
      await expect(prompt.outcome).rejects.toMatchObject({ code: 'expired' });
    }
  });

  it('refuses prompts whose gate check started before a cancel', () => {
    const { prompts, request } = setup();
    const epoch = prompts.epoch();
    prompts.cancelAll(new ToolError('paused', 'paused'));
    expect(() => request(call({}), epoch)).toThrow(expect.objectContaining({ code: 'paused' }));
    expect(prompts.list()).toEqual([]);
    expect(request(call({}))).toBeDefined();
  });

  it('limits how many prompts wait at once', () => {
    const { request } = setup();
    for (let i = 0; i < MAX_PROMPTS; i++) {
      request(call({ i }));
    }
    expect(() => request(call({ i: 'one more' }))).toThrow(
      expect.objectContaining({ code: 'too_many_pending' }),
    );
  });

  it('limits how much the waiting prompts hold together', () => {
    const { request } = setup();
    const batchCall = (n: number) =>
      call(
        { operations: [{ op: 'create', parentId: '1', title: String(n).repeat(3 << 20) }] },
        'agent',
        'bookmarks_batch',
      );
    request(batchCall(1));
    request(batchCall(2));
    expect(() => request(batchCall(3))).toThrow(
      expect.objectContaining({
        code: 'too_many_pending',
        message: expect.stringContaining('8 MiB'),
      }),
    );
    // Smaller requests still fit beside them.
    expect(request(call({ small: true }))).toBeDefined();
  });

  it('cancels every prompt', async () => {
    const { prompts, request } = setup();
    const a = request(call({ a: 1 }));
    const b = request(call({ b: 1 }));
    prompts.cancelAll(new ToolError('paused', 'paused'));
    await expect(a.outcome).rejects.toMatchObject({ code: 'paused' });
    await expect(b.outcome).rejects.toMatchObject({ code: 'paused' });
    expect(prompts.list()).toEqual([]);
  });
});
