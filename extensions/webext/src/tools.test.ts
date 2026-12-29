import { readFileSync } from 'node:fs';
import { afterEach, describe, expect, it, vi } from 'vite-plus/test';
import { AccessDenied, DEFAULT_POLICY, type AccessState } from './access';
import type { ToolCall } from './connection';
import type { Capability } from './protocol';
import { Prompts } from './prompts';
import {
  bundledTools,
  createDispatch,
  getCapabilities,
  InvalidArgs,
  type DispatchDeps,
  type Tool,
} from './tools';

const call = (tool: string, args: unknown = {}): ToolCall => ({
  type: 'call',
  callId: 7,
  tool,
  caller: 'agent',
  callerId: 'tok_agent',
  args,
});

const allow = async () => {};

/** A dispatcher whose calls never wait for approval. */
function testDispatch(tools: ReadonlyMap<string, Tool>, deps: DispatchDeps) {
  const dispatch = createDispatch(tools, deps);
  return (c: ToolCall) =>
    dispatch(c, () => {
      throw new Error('unexpected call_pending');
    });
}

describe('dispatch', () => {
  const tools = new Map<string, Tool>([
    ['echo', { run: async (args) => args }],
    ['reader', { capability: 'read', run: async () => 'read it' }],
    [
      'picky',
      {
        run: async () => {
          throw new InvalidArgs('bad input');
        },
      },
    ],
    [
      'broken',
      {
        run: async () => {
          throw new Error('browser API failed');
        },
      },
    ],
  ]);
  const dispatch = testDispatch(tools, { requireAccess: allow });

  it('answers with the handler result', async () => {
    expect(await dispatch(call('echo', { a: 1 }))).toEqual({
      type: 'call_result',
      callId: 7,
      result: { a: 1 },
    });
  });

  it('reports unknown tools, including names on Object.prototype', async () => {
    for (const tool of ['nope', 'constructor', '__proto__', 'toString']) {
      expect(await dispatch(call(tool)), tool).toMatchObject({
        type: 'call_error',
        callId: 7,
        code: 'unknown_tool',
      });
    }
  });

  it('maps handler failures to error codes', async () => {
    expect(await dispatch(call('picky'))).toEqual({
      type: 'call_error',
      callId: 7,
      code: 'invalid_args',
      message: 'bad input',
    });
    expect(await dispatch(call('broken'))).toEqual({
      type: 'call_error',
      callId: 7,
      code: 'internal',
      message: 'browser API failed',
    });
  });

  it('cuts long error messages without splitting a surrogate pair', async () => {
    const long = testDispatch(
      new Map<string, Tool>([
        [
          'wordy',
          {
            run: async () => {
              throw new Error(`${'x'.repeat(1999)}😀 and more`);
            },
          },
        ],
      ]),
      { requireAccess: allow },
    );
    const reply = await long(call('wordy'));
    if (reply.type !== 'call_error') {
      throw new Error(reply.type);
    }
    expect(reply.message).toHaveLength(2000);
    expect(reply.message.isWellFormed()).toBe(true);
  });

  it('checks access before gated tools and tracks only calls that run', async () => {
    const checked: Capability[] = [];
    const events: string[] = [];
    const gated = testDispatch(tools, {
      requireAccess: async (capabilities) => {
        checked.push(...capabilities);
        throw new AccessDenied('approval_required', 'unlock first');
      },
      started: (c) => {
        events.push(`start ${c.tool}`);
        return () => events.push(`end ${c.tool}`);
      },
    });
    expect(await gated(call('reader'))).toEqual({
      type: 'call_error',
      callId: 7,
      code: 'approval_required',
      message: 'unlock first',
    });
    expect(checked).toEqual(['read']);
    expect(await gated(call('echo', 1))).toMatchObject({ type: 'call_result', result: 1 });
    expect(await gated(call('broken'))).toMatchObject({ code: 'internal' });
    expect(events).toEqual(['start echo', 'end echo', 'start broken', 'end broken']);
  });
});

describe('dispatch with prompts', () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  function setup(approved: { setting: 'prompt' | 'paused' } = { setting: 'prompt' }) {
    const runs: unknown[] = [];
    const unlocks: unknown[] = [];
    const tools = new Map<string, Tool>([
      [
        'reader',
        {
          capability: 'read',
          check: (args) => {
            if (args === 'bad') {
              throw new InvalidArgs('bad input');
            }
          },
          run: async (args, context) => {
            // Passes only if an approved call's recheck counts the approval.
            await context.recheck();
            runs.push(args);
            return 'read it';
          },
        },
      ],
    ]);
    const prompts = new Prompts(() => {});
    const dispatch = createDispatch(tools, {
      prompts,
      requireAccess: async (_, ok) => {
        if (!ok || approved.setting === 'paused') {
          throw new AccessDenied(ok ? 'paused' : 'approval_required', 'needs approval');
        }
      },
      unlock: async (duration, scope) => {
        unlocks.push([duration, scope]);
      },
    });
    const pending: { callId: number; requestId: string; expiresAt: string }[] = [];
    const run = (c: ToolCall) =>
      dispatch(c, (p) => {
        pending.push({ callId: c.callId, ...p });
      });
    return { prompts, run, runs, unlocks, pending };
  }

  it('waits for approval, then runs the call once for every identical request', async () => {
    const { prompts, run, runs, pending } = setup();
    const first = run(call('reader', { q: 1 }));
    const again = run({ ...call('reader', { q: 1 }), callId: 8 });
    await vi.waitFor(() => expect(pending).toHaveLength(2));
    expect(pending[0]!.requestId).toBe(pending[1]!.requestId);
    expect(Date.parse(pending[0]!.expiresAt)).toBeGreaterThan(Date.now());
    expect(prompts.list()).toHaveLength(1);
    prompts.decide(pending[0]!.requestId, { type: 'approve' });
    expect(await first).toEqual({ type: 'call_result', callId: 7, result: 'read it' });
    expect(await again).toEqual({ type: 'call_result', callId: 8, result: 'read it' });
    expect(runs).toEqual([{ q: 1 }]);
    expect(prompts.list()).toEqual([]);
  });

  it('checks arguments before prompting', async () => {
    const { run, pending } = setup();
    expect(await run(call('reader', 'bad'))).toMatchObject({ code: 'invalid_args' });
    expect(pending).toEqual([]);
  });

  it('reports denial and opens the chosen unlock window on approval', async () => {
    const { prompts, run, unlocks, pending } = setup();
    const denied = run(call('reader', 1));
    await vi.waitFor(() => expect(pending).toHaveLength(1));
    prompts.decide(pending[0]!.requestId, { type: 'deny' });
    expect(await denied).toMatchObject({ type: 'call_error', code: 'denied' });

    const once = run(call('reader', 2));
    await vi.waitFor(() => expect(pending).toHaveLength(2));
    prompts.decide(pending[1]!.requestId, { type: 'approve', unlock: '5m' });
    expect(await once).toMatchObject({ type: 'call_result' });
    const all = run(call('reader', 3));
    await vi.waitFor(() => expect(pending).toHaveLength(3));
    prompts.decide(pending[2]!.requestId, { type: 'approve', unlock: '1h', includeOthers: true });
    expect(await all).toMatchObject({ type: 'call_result' });
    expect(unlocks).toEqual([
      ['5m', ['read']],
      ['1h', undefined],
    ]);
  });

  it('still checks the gate after approval', async () => {
    const approved = { setting: 'paused' as const };
    const { prompts, run, runs, pending } = setup(approved);
    const reply = run(call('reader'));
    await vi.waitFor(() => expect(pending).toHaveLength(1));
    prompts.decide(pending[0]!.requestId, { type: 'approve' });
    expect(await reply).toMatchObject({ code: 'paused' });
    expect(runs).toEqual([]);
  });

  it('does not prompt for a call whose gate check outlasted a cancel', async () => {
    let release!: () => void;
    const gate = new Promise<void>((resolve) => (release = resolve));
    const prompts = new Prompts(() => {});
    const dispatch = createDispatch(
      new Map<string, Tool>([['reader', { capability: 'read', run: async () => 1 }]]),
      {
        prompts,
        requireAccess: async () => {
          await gate;
          throw new AccessDenied('approval_required', 'needs approval');
        },
      },
    );
    const onPending = vi.fn();
    const reply = dispatch(call('reader'), onPending);
    prompts.cancelAll(new AccessDenied('paused', 'the user paused SurfTap'));
    release();
    expect(await reply).toMatchObject({ type: 'call_error', code: 'paused' });
    expect(onPending).not.toHaveBeenCalled();
    expect(prompts.list()).toEqual([]);
  });

  it('asks before every change the hub admin starts, even in an unlock window', async () => {
    const prompts = new Prompts(() => {});
    const runs: unknown[] = [];
    const tools = new Map<string, Tool>([
      ['reader', { capability: 'read', run: async () => 'read it' }],
      ['writer', { capability: 'write', run: async (args) => runs.push(args) }],
    ]);
    const deps: DispatchDeps = { prompts, requireAccess: allow };
    const dispatch = createDispatch(tools, deps);
    const pending: string[] = [];
    const admin = (c: ToolCall): ToolCall => ({ ...c, caller: 'SurfTap admin', callerId: 'admin' });
    const run = (c: ToolCall) => dispatch(c, (p) => pending.push(p.requestId));

    expect(await run(admin(call('reader')))).toMatchObject({ result: 'read it' });
    expect(await run(call('writer', 1))).toMatchObject({ type: 'call_result' });
    expect(pending).toEqual([]);
    const reply = run(admin(call('writer', 2)));
    await vi.waitFor(() => expect(pending).toHaveLength(1));
    expect(runs).toEqual([1]);
    prompts.decide(pending[0]!, { type: 'approve' });
    expect(await reply).toMatchObject({ type: 'call_result' });
    expect(runs).toEqual([1, 2]);

    const unprompted = testDispatch(tools, { requireAccess: allow });
    expect(await unprompted(admin(call('writer', 3)))).toMatchObject({
      code: 'approval_required',
    });
  });

  it('fails with approval_required when no prompts are available', async () => {
    const dispatch = testDispatch(
      new Map<string, Tool>([['reader', { capability: 'read', run: async () => 1 }]]),
      {
        requireAccess: async () => {
          throw new AccessDenied('approval_required', 'needs approval');
        },
      },
    );
    expect(await dispatch(call('reader'))).toMatchObject({ code: 'approval_required' });
  });
});

describe('dispatch for tools that need several capabilities', () => {
  function setup(settings: Record<string, 'prompt' | 'always' | 'not_offered'>) {
    const checks: unknown[] = [];
    const unlocks: unknown[] = [];
    const prompts = new Prompts(() => {});
    const tools = new Map<string, Tool>([
      [
        'both',
        {
          capability: () => ['delete', 'write'],
          run: async (_args, context) => {
            await context.recheck();
            return 'done';
          },
        },
      ],
    ]);
    const dispatch = createDispatch(tools, {
      prompts,
      requireAccess: async (capabilities, approved) => {
        checks.push(approved === undefined ? [capabilities] : [capabilities, approved]);
        let ask: AccessDenied | undefined;
        for (const capability of capabilities) {
          const setting = settings[capability];
          if (setting === 'not_offered') {
            throw new AccessDenied('not_offered', `no ${capability}`);
          }
          if (setting === 'prompt' && !approved) {
            ask ??= new AccessDenied('approval_required', 'ask');
          }
        }
        if (ask) {
          throw ask;
        }
      },
      unlock: async (duration, scope) => {
        unlocks.push([duration, scope]);
      },
    });
    const pending: { requestId: string }[] = [];
    const run = () => dispatch(call('both'), (p) => pending.push(p));
    return { checks, unlocks, prompts, pending, run };
  }

  it('asks once, naming every one, and checks every one again', async () => {
    const { checks, prompts, pending, run } = setup({ write: 'prompt', delete: 'always' });
    const reply = run();
    await vi.waitFor(() => expect(pending).toHaveLength(1));
    expect(prompts.list()[0]!.capabilities).toEqual(['write', 'delete']);
    prompts.decide(pending[0]!.requestId, { type: 'approve' });
    expect(await reply).toMatchObject({ type: 'call_result', result: 'done' });
    // Each check covers both capabilities in one reading.
    expect(checks).toEqual([
      [['write', 'delete']],
      [['write', 'delete'], true],
      [['write', 'delete'], true],
    ]);
  });

  it('unlocks every one it names unless the user includes the others', async () => {
    const { unlocks, prompts, pending, run } = setup({ write: 'prompt', delete: 'prompt' });
    const first = run();
    await vi.waitFor(() => expect(pending).toHaveLength(1));
    prompts.decide(pending[0]!.requestId, { type: 'approve', unlock: '5m' });
    await first;
    const second = run();
    await vi.waitFor(() => expect(pending).toHaveLength(2));
    prompts.decide(pending[1]!.requestId, { type: 'approve', unlock: '1h', includeOthers: true });
    await second;
    expect(unlocks).toEqual([
      ['5m', ['write', 'delete']],
      ['1h', undefined],
    ]);
  });

  it('does not ask when any of them refuses outright', async () => {
    for (const settings of [
      { write: 'not_offered', delete: 'prompt' },
      { write: 'prompt', delete: 'not_offered' },
    ] as const) {
      const { prompts, pending, run } = setup(settings);
      expect(await run()).toMatchObject({ code: 'not_offered' });
      expect(pending).toEqual([]);
      expect(prompts.list()).toEqual([]);
    }
  });
});

describe('bundled tools', () => {
  const tree = async () => [
    {
      id: '0',
      title: '',
      children: [
        {
          id: '1',
          title: 'Bar',
          folderType: 'bookmarks-bar',
          syncing: false,
          children: [
            { id: '5', parentId: '1', index: 0, title: 'Rust', url: 'https://rust-lang.org/' },
          ],
        },
      ],
    },
  ];
  const dispatch = testDispatch(bundledTools(tree), { requireAccess: allow });

  it('need read access, except get_capabilities', () => {
    const tools = bundledTools(tree);
    expect(tools.get('surftap_get_capabilities')!.capability).toBeUndefined();
    for (const name of [
      'bookmarks_get_tree',
      'bookmarks_get_children',
      'bookmarks_get',
      'bookmarks_search',
      'bookmarks_backup',
    ]) {
      expect(tools.get(name)!.capability, name).toBe('read');
    }
  });

  it('send the flat tree as a backup', async () => {
    const run = createDispatch(bundledTools(tree), { requireAccess: allow });
    const saved: unknown[] = [];
    const saveBackup = async (data: unknown) => {
      saved.push(data);
      return { backupId: 'bak_1', folderCount: 1, bookmarkCount: 1 };
    };
    const noPending = () => {};
    expect(await run(call('bookmarks_backup', { note: 'before' }), noPending, saveBackup)).toEqual({
      type: 'call_result',
      callId: 7,
      result: { backupId: 'bak_1', folderCount: 1, bookmarkCount: 1 },
    });
    expect(saved).toEqual([
      {
        note: 'before',
        nodes: [
          expect.objectContaining({ id: '1', path: '/bar', childCount: 1 }),
          expect.objectContaining({ id: '5', path: '/bar/Rust' }),
        ],
      },
    ]);
    await run(call('bookmarks_backup', {}), noPending, saveBackup);
    expect(saved[1]).not.toHaveProperty('note');
    expect(await run(call('bookmarks_backup', { note: 1 }), noPending)).toMatchObject({
      code: 'invalid_args',
    });
    expect(await run(call('bookmarks_backup', {}), noPending)).toMatchObject({
      code: 'internal',
      message: 'backups need a hub connection',
    });
  });

  it('validate arguments against the schema', async () => {
    expect(await dispatch(call('bookmarks_get', { ids: [] }))).toMatchObject({
      code: 'invalid_args',
    });
    expect(await dispatch(call('bookmarks_search', { qery: 'x' }))).toMatchObject({
      code: 'invalid_args',
    });
    expect(await dispatch(call('bookmarks_get_tree', null))).toMatchObject({
      code: 'invalid_args',
    });
  });

  it('read the tree', async () => {
    expect(await dispatch(call('bookmarks_search', { query: 'rust' }))).toMatchObject({
      type: 'call_result',
      result: { nodes: [{ id: '5', path: '/bar/Rust' }], truncated: false },
    });
    expect(await dispatch(call('bookmarks_get', { ids: ['9'] }))).toMatchObject({
      code: 'not_found',
    });
  });
});

describe('getCapabilities', () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  const tree = async () => [
    {
      id: '0',
      title: '',
      children: [{ id: '1', title: 'Bar', folderType: 'bookmarks-bar', syncing: true }],
    },
  ];
  const locked = async (): Promise<AccessState> => ({ policy: DEFAULT_POLICY });

  it('reports the bookmarks module, roots, and access', async () => {
    expect(await getCapabilities({}, tree, locked)).toEqual({
      modules: ['bookmarks'],
      roots: [
        {
          id: '1',
          title: 'Bar',
          path: '/bar',
          role: 'bar',
          storage: 'account',
          readOnly: false,
          folderType: 'bookmarks-bar',
          syncing: true,
        },
      ],
      warnings: [],
      access: { settings: DEFAULT_POLICY.capabilities },
    });
  });

  it('rejects arguments', async () => {
    for (const args of [{ extra: 1 }, null, [], 'x']) {
      await expect(getCapabilities(args, tree, locked)).rejects.toBeInstanceOf(InvalidArgs);
    }
  });

  it('produces the shared tool-calls fixture result', async () => {
    const fixture = JSON.parse(
      readFileSync(new URL('../../../protocol/fixtures/tool-calls.json', import.meta.url), 'utf8'),
    ) as { callResult: { result: unknown } };
    const fixtureTree = async () => [
      {
        id: '0',
        title: '',
        folderLimits: { write: ['12', '34', 'gone'] },
        children: [
          {
            id: '1',
            title: 'Bookmarks bar',
            folderType: 'bookmarks-bar',
            syncing: false,
            children: ['12', '34'].map((id) => ({ id, parentId: '1', title: id, children: [] })),
          },
          { id: '4', title: 'Managed bookmarks', folderType: 'managed' },
          {
            id: '2',
            title: '',
            folderType: 'other',
            syncing: false,
            override: { id: '2', hidden: true },
          },
        ],
      },
    ];
    const now = Date.parse('2026-12-26T12:00:00.000Z');
    vi.useFakeTimers({ now });
    const state = async (): Promise<AccessState> => ({
      policy: {
        version: 1,
        capabilities: { read: 'always', write: 'prompt', delete: 'not_offered' },
      },
      unlockStartedAt: now - 1,
      unlockSession: now - 1,
      unlockExpiresAt: now + 5 * 60_000,
      unlockScope: ['write'],
    });
    expect(await getCapabilities({}, fixtureTree, state)).toEqual(fixture.callResult.result);
  });
});
