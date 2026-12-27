import { describe, expect, it, vi } from 'vite-plus/test';
import { AccessDenied } from './access';
import { fakeBrowser, setup } from './testing/fake-bookmarks';
import { bundledTools } from './tools';

const daily = [
  { op: 'create', ref: '$daily', parentId: '2', title: 'Daily' },
  { op: 'create', parentId: '$daily', title: 'Crates', url: 'https://crates.io/' },
  { op: 'move', id: '5', parentId: '$daily', index: 0 },
];

describe('bookmarks_batch', () => {
  it('needs read access for a dry run, else write and delete for what it does', () => {
    const { capability } = bundledTools(async () => [], fakeBrowser().writes).get(
      'bookmarks_batch',
    )!;
    const of = capability as (args: unknown) => string[];
    expect(of({ operations: daily, dryRun: true })).toEqual(['read']);
    expect(of({ operations: daily })).toEqual(['write']);
    expect(of({ operations: [...daily, { op: 'delete', id: '7' }] })).toEqual(['write', 'delete']);
    expect(of({ operations: [{ op: 'delete', id: '7' }] })).toEqual(['delete']);
  });

  it('plans a dry run with paths and changes nothing', async () => {
    const { call, writes, saved, requireAccess } = setup();
    expect(await call('bookmarks_batch', { operations: daily, dryRun: true })).toEqual({
      type: 'call_result',
      callId: 7,
      result: {
        complete: true,
        operations: [
          {
            index: 0,
            op: 'create',
            status: 'planned',
            ref: '$daily',
            node: expect.objectContaining({ id: '$daily', path: '/other/Daily', childCount: 0 }),
          },
          {
            index: 1,
            op: 'create',
            status: 'planned',
            node: expect.objectContaining({
              id: '$#1',
              parentId: '$daily',
              path: '/other/Daily/Crates',
            }),
          },
          {
            index: 2,
            op: 'move',
            status: 'planned',
            node: expect.objectContaining({ id: '5', index: 0, path: '/other/Daily/Rust' }),
          },
        ],
      },
    });
    expect(writes.create).not.toHaveBeenCalled();
    expect(writes.move).not.toHaveBeenCalled();
    expect(saved).toEqual([]);
    expect(requireAccess.mock.calls).toEqual([['read']]);
  });

  it('applies operations in order, giving refs the IDs the browser chose', async () => {
    const { call, saved, titles } = setup();
    expect(await call('bookmarks_batch', { operations: daily })).toMatchObject({
      result: {
        complete: true,
        snapshotId: 'snap_1',
        operations: [
          { status: 'applied', ref: '$daily', node: { id: '100', path: '/other/Daily' } },
          { status: 'applied', node: { id: '101', parentId: '100' } },
          { status: 'applied', node: { id: '5', parentId: '100', path: '/other/Daily/Rust' } },
        ],
      },
    });
    expect(saved).toHaveLength(1);
    expect(await titles('100')).toEqual(['Rust', 'Crates']);
  });

  it('takes no snapshot for a batch of only creates', async () => {
    const { call, saved } = setup();
    const result = await call('bookmarks_batch', { operations: daily.slice(0, 2) });
    expect(result).toMatchObject({ result: { complete: true } });
    expect(result).not.toHaveProperty('result.snapshotId');
    expect(saved).toEqual([]);
  });

  it('moves to final positions using the tree as earlier operations left it', async () => {
    const { call, titles } = setup();
    const operations = [
      ...['A', 'B', 'C'].map((title) => ({
        op: 'create',
        ref: `$${title}`,
        parentId: '2',
        title,
        url: 'https://a.test/',
      })),
      { op: 'move', id: '$A', index: 1 },
    ];
    expect(await call('bookmarks_batch', { operations })).toMatchObject({
      result: { complete: true, operations: { 3: { node: { index: 1 } } } },
    });
    expect(await titles('2')).toEqual(['B', 'A', 'C']);
  });

  it('changes nothing when any operation could not run', async () => {
    const { call, writes, saved } = setup();
    const refused = async (operations: unknown[]) => {
      const reply = await call('bookmarks_batch', { operations });
      expect(reply).toMatchObject({ type: 'call_error' });
      return reply;
    };
    expect(await refused(daily.slice(1))).toMatchObject({
      code: 'invalid_args',
      message: 'operations[0] (create): $daily is not the ref of an earlier create',
    });
    expect(await refused([daily[0], daily[0]])).toMatchObject({
      message: 'operations[1] (create): ref $daily is used twice',
    });
    expect(
      await refused([
        { op: 'delete', id: '5' },
        { op: 'update', id: '5', title: 'x' },
      ]),
    ).toMatchObject({
      code: 'not_found',
      message: expect.stringMatching(/^operations\[1\] \(update\)/),
    });
    expect(await refused([...daily, { op: 'delete', id: '$daily' }])).toMatchObject({
      code: 'not_empty',
      message: expect.stringContaining('/other/Daily'),
    });
    expect(await refused([{ op: 'move', id: '6', parentId: '7' }])).toMatchObject({
      code: 'invalid_args',
    });
    expect(
      await refused([{ op: 'create', parentId: '1', title: 'x', ref: 'daily' }]),
    ).toMatchObject({ code: 'invalid_args' });
    expect(writes.create).not.toHaveBeenCalled();
    expect(writes.move).not.toHaveBeenCalled();
    expect(writes.remove).not.toHaveBeenCalled();
    expect(saved).toEqual([]);
  });

  it('refuses more than 200 operations with its own code', async () => {
    const { call } = setup();
    const operations = Array.from({ length: 201 }, () => daily[1]);
    expect(await call('bookmarks_batch', { operations })).toMatchObject({
      code: 'batch_too_large',
      message: '201 operations; a batch holds at most 200',
    });
  });

  it('stops at the first failure and reports what was applied', async () => {
    const { call, writes } = setup();
    vi.mocked(writes.create).mockRejectedValueOnce(new Error('the browser said no'));
    expect(await call('bookmarks_batch', { operations: daily })).toMatchObject({
      result: {
        complete: false,
        snapshotId: 'snap_1',
        operations: [
          {
            index: 0,
            status: 'failed',
            error: { code: 'internal', message: 'the browser said no' },
          },
        ],
      },
    });
    expect(writes.move).not.toHaveBeenCalled();
  });

  it('carries on after failures with stopOnError false', async () => {
    const { call, writes } = setup();
    vi.mocked(writes.create).mockRejectedValueOnce(new Error('the browser said no'));
    const reply = await call('bookmarks_batch', {
      operations: [...daily, { op: 'update', id: '7', title: 'Docs.rs' }],
      stopOnError: false,
    });
    expect(reply).toMatchObject({
      result: {
        complete: false,
        operations: [
          { status: 'failed' },
          { status: 'failed', error: { code: 'not_found', message: '$daily was not created' } },
          { status: 'failed', error: { message: '$daily was not created' } },
          { status: 'applied', node: { id: '7', title: 'Docs.rs' } },
        ],
      },
    });
  });

  it('changes nothing if the snapshot is not saved', async () => {
    const { call, writes } = setup({ saveFails: true });
    expect(await call('bookmarks_batch', { operations: daily })).toMatchObject({
      code: 'snapshot_failed',
    });
    expect(writes.create).not.toHaveBeenCalled();
  });

  it('deletes nothing if a deleted folder changed while the snapshot was saved', async () => {
    const { call, writes } = setup({
      onSave: ({ insert }) => insert('6', { id: '50', title: 'Late', url: 'https://late.test/' }),
    });
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'update', id: '5', title: 'x' },
          { op: 'delete', id: '6', recursive: true },
        ],
      }),
    ).toMatchObject({ code: 'conflict' });
    expect(writes.update).not.toHaveBeenCalled();
    expect(writes.removeTree).not.toHaveBeenCalled();
  });

  it('stops when access ends, even with stopOnError false', async () => {
    let checks = 0;
    const { call, writes } = setup({
      access: async () => {
        // Write and delete at the gate and before each step: the second
        // step's first check fails.
        if (++checks === 5) {
          throw new Error('the unlock window closed');
        }
      },
    });
    expect(
      await call('bookmarks_batch', {
        operations: [...daily, { op: 'delete', id: '7' }],
        stopOnError: false,
      }),
    ).toMatchObject({
      result: {
        complete: false,
        operations: [
          { status: 'applied' },
          { status: 'failed', error: { message: 'the unlock window closed' } },
        ],
      },
    });
    expect(writes.create).toHaveBeenCalledTimes(1);
    expect(writes.remove).not.toHaveBeenCalled();
  });

  it('refuses a batch that deletes when the browser does not offer write', async () => {
    const { call, writes } = setup({
      access: async (capability) => {
        if (capability === 'write') {
          throw new AccessDenied('not_offered', 'this browser does not offer write');
        }
      },
    });
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'create', ref: '$temp', parentId: '2', title: 'Temp' },
          { op: 'update', id: '5', title: 'Taken' },
          { op: 'delete', id: '$temp' },
        ],
      }),
    ).toMatchObject({ code: 'not_offered' });
    expect(writes.create).not.toHaveBeenCalled();
  });

  it('checks what earlier steps move into a deleted folder for changes during the snapshot', async () => {
    const { call, writes } = setup({
      onSave: ({ insert }) => insert('6', { id: '50', title: 'Late', url: 'https://late.test/' }),
    });
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'create', ref: '$trash', parentId: '2', title: 'Trash' },
          { op: 'move', id: '6', parentId: '$trash' },
          { op: 'delete', id: '$trash', recursive: true },
        ],
      }),
    ).toMatchObject({ code: 'conflict', message: expect.stringMatching(/^\/bar\/Dev changed/) });
    expect(writes.create).not.toHaveBeenCalled();
  });

  it('does not delete a folder that does not hold what the plan expected', async () => {
    const { call, writes, titles } = setup();
    vi.mocked(writes.move).mockRejectedValueOnce(new Error('the browser said no'));
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'move', id: '7', parentId: '2' },
          { op: 'delete', id: '6' },
        ],
        stopOnError: false,
      }),
    ).toMatchObject({
      result: {
        complete: false,
        operations: [
          { status: 'failed' },
          {
            status: 'failed',
            error: {
              code: 'conflict',
              message:
                '/bar/Dev does not hold what the batch planned to delete, so it was not deleted',
            },
          },
        ],
      },
    });
    expect(writes.remove).not.toHaveBeenCalled();
    expect(writes.removeTree).not.toHaveBeenCalled();
    expect(await titles('6')).toEqual(['Docs']);
  });

  it('reports a step that ran as applied after earlier failures, as the tree ends up', async () => {
    const { call, writes } = setup();
    vi.mocked(writes.create).mockRejectedValueOnce(new Error('the browser said no'));
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'create', ref: '$t', parentId: '2', title: 'T' },
          { op: 'move', id: '5', parentId: '$t' },
          { op: 'update', id: '5', title: 'Renamed' },
        ],
        stopOnError: false,
      }),
    ).toMatchObject({
      result: {
        operations: [
          { status: 'failed' },
          { status: 'failed', error: { message: '$t was not created' } },
          { status: 'applied', node: { id: '5', parentId: '1', path: '/bar/Renamed' } },
        ],
      },
    });
  });

  it('checks access after reading a folder and right before deleting it', async () => {
    let closed = false;
    const { call, writes } = setup({
      access: async () => {
        if (closed) {
          throw new Error('the unlock window closed');
        }
      },
    });
    const read = vi.mocked(writes.getSubTree).getMockImplementation()!;
    vi.mocked(writes.getSubTree).mockImplementation(async (id) => {
      closed = true;
      return read(id);
    });
    expect(
      await call('bookmarks_batch', { operations: [{ op: 'delete', id: '5' }] }),
    ).toMatchObject({
      result: {
        complete: false,
        operations: [{ status: 'failed', error: { message: 'the unlock window closed' } }],
      },
    });
    expect(writes.remove).not.toHaveBeenCalled();
  });

  for (const readsAllowed of [Infinity, 3]) {
    it(`works out Chromium move positions after a failed step${readsAllowed === 3 ? ', even if the tree cannot be read' : ''}`, async () => {
      const { call, writes, titles } = setup({ readsAllowed });
      await call('bookmarks_batch', {
        operations: ['A', 'B', 'C'].map((title) => ({
          op: 'create',
          parentId: '2',
          title,
          url: 'https://a.test/',
        })),
      });
      vi.mocked(writes.move).mockRejectedValueOnce(new Error('the browser said no'));
      expect(
        await call('bookmarks_batch', {
          operations: [
            { op: 'move', id: '102', index: 0 },
            { op: 'move', id: '102', index: 1 },
          ],
          stopOnError: false,
        }),
      ).toMatchObject({
        result: {
          operations: [{ status: 'failed' }, { status: 'applied', node: { id: '102', index: 1 } }],
        },
      });
      expect(await titles('2')).toEqual(['A', 'C', 'B']);
    });
  }

  it('reports each step as it left the node, before and after a failure', async () => {
    const titlesOf = (reply: unknown) =>
      (reply as { result: { operations: { node?: { title: string } }[] } }).result.operations.map(
        (each) => each.node?.title,
      );
    const fails = { op: 'move', id: '7', parentId: '2' };
    const renames = [
      { op: 'update', id: '5', title: 'First' },
      { op: 'update', id: '5', title: 'Second' },
    ];
    for (const operations of [
      [...renames, fails],
      [fails, ...renames],
    ]) {
      const { call, writes } = setup();
      vi.mocked(writes.move).mockRejectedValueOnce(new Error('the browser said no'));
      const reply = await call('bookmarks_batch', { operations, stopOnError: false });
      expect(titlesOf(reply).filter(Boolean)).toEqual(['First', 'Second']);
    }
  });
});
