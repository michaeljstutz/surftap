import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vite-plus/test';
import type { ToolCall } from './connection';
import { createDispatch, getCapabilities, InvalidArgs } from './tools';

const call = (tool: string, args: unknown = {}): ToolCall => ({
  type: 'call',
  callId: 7,
  tool,
  caller: 'agent',
  args,
});

describe('dispatch', () => {
  const dispatch = createDispatch(
    new Map([
      ['echo', async (args: unknown) => args],
      [
        'picky',
        async () => {
          throw new InvalidArgs('bad input');
        },
      ],
      [
        'broken',
        async () => {
          throw new Error('browser API failed');
        },
      ],
    ]),
  );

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
});

describe('getCapabilities', () => {
  const tree = async () => [
    {
      id: '0',
      title: '',
      children: [{ id: '1', title: 'Bar', folderType: 'bookmarks-bar', syncing: true }],
    },
  ];

  it('reports the bookmarks module and roots', async () => {
    expect(await getCapabilities({}, tree)).toEqual({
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
    });
  });

  it('rejects arguments', async () => {
    for (const args of [{ extra: 1 }, null, [], 'x']) {
      await expect(getCapabilities(args, tree)).rejects.toBeInstanceOf(InvalidArgs);
    }
  });
});

describe('tool-calls fixture', () => {
  it('getCapabilities produces the shared result', async () => {
    const fixture = JSON.parse(
      readFileSync(new URL('../../../protocol/fixtures/tool-calls.json', import.meta.url), 'utf8'),
    ) as { callResult: { result: unknown } };
    const tree = async () => [
      {
        id: '0',
        title: '',
        children: [
          { id: '1', title: 'Bookmarks bar', folderType: 'bookmarks-bar', syncing: false },
          { id: '4', title: 'Managed bookmarks', folderType: 'managed' },
        ],
      },
    ];
    expect(await getCapabilities({}, tree)).toEqual(fixture.callResult.result);
  });
});
