import { readFileSync } from 'node:fs';
import { afterEach, describe, expect, it, vi } from 'vite-plus/test';
import { AccessDenied, DEFAULT_POLICY, type AccessState } from './access';
import type { ToolCall } from './connection';
import type { Capability } from './protocol';
import { bundledTools, createDispatch, getCapabilities, InvalidArgs, type Tool } from './tools';

const call = (tool: string, args: unknown = {}): ToolCall => ({
  type: 'call',
  callId: 7,
  tool,
  caller: 'agent',
  args,
});

const allow = async () => {};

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
  const dispatch = createDispatch(tools, { requireAccess: allow });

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
    const long = createDispatch(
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
    const gated = createDispatch(tools, {
      requireAccess: async (capability) => {
        checked.push(capability);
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
  const dispatch = createDispatch(bundledTools(tree), { requireAccess: allow });

  it('need read access, except get_capabilities', () => {
    const tools = bundledTools(tree);
    expect(tools.get('surftap_get_capabilities')!.capability).toBeUndefined();
    for (const name of [
      'bookmarks_get_tree',
      'bookmarks_get_children',
      'bookmarks_get',
      'bookmarks_search',
    ]) {
      expect(tools.get(name)!.capability, name).toBe('read');
    }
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
        children: [
          { id: '1', title: 'Bookmarks bar', folderType: 'bookmarks-bar', syncing: false },
          { id: '4', title: 'Managed bookmarks', folderType: 'managed' },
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
