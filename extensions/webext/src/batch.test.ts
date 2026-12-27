import { describe, expect, it, vi } from 'vite-plus/test';
import { AccessDenied } from './access';
import { Prompts } from './prompts';
import type { BatchResult } from './protocol';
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
    // At the gate, and again after the size check.
    expect(requireAccess.mock.calls).toEqual([[['read']], [['read']]]);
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

  it('refuses more than 5,000 operations with its own code', async () => {
    const { call } = setup();
    const operations = Array.from({ length: 5001 }, () => daily[1]);
    expect(await call('bookmarks_batch', { operations })).toMatchObject({
      code: 'batch_too_large',
      message: '5001 operations; a batch holds at most 5000',
    });
  });

  it('refuses a batch whose result would be too large for the hub', async () => {
    const { call, writes } = setup();
    // Each node carries its title twice, in `title` and `path`.
    const operations = Array.from({ length: 130 }, () => ({
      op: 'create',
      parentId: '2',
      title: 'x'.repeat(50_000),
      url: 'https://example.com/',
    }));
    expect(await call('bookmarks_batch', { operations })).toMatchObject({
      code: 'batch_too_large',
      message: expect.stringContaining('more than 12 MiB'),
    });
    expect(writes.create).not.toHaveBeenCalled();
  });

  it('stops planning once the result passes its budget, before building the rest', async () => {
    const { call, writes } = setup();
    // A deep folder's long path repeats in every node created inside it.
    const long = 'p'.repeat(60_000);
    const operations = [
      { op: 'create', ref: '$a', parentId: '2', title: long },
      { op: 'create', ref: '$b', parentId: '$a', title: long },
      ...Array.from({ length: 4998 }, () => ({
        op: 'create',
        parentId: '$b',
        title: 'x',
        url: 'https://example.com/',
      })),
    ];
    const reply = await call('bookmarks_batch', { operations });
    expect(reply).toMatchObject({ code: 'batch_too_large' });
    // About 120 KB of path per node: the budget runs out near operation 100.
    const index = Number(/operations\[(\d+)\]/.exec((reply as { message: string }).message)![1]);
    expect(index).toBeLessThan(200);
    expect(writes.create).not.toHaveBeenCalled();
  });

  it('leaves out nodes when failed steps make the result larger than planned', async () => {
    const { call, writes } = setup();
    // A folder whose long title the batch means to shorten first.
    const long = 'x'.repeat(90_000);
    const folder = await writes.create({ parentId: '2', title: long });
    vi.mocked(writes.update).mockRejectedValueOnce(new Error('the browser said no'));
    const operations = [
      { op: 'update', id: folder.id, title: 'Short' },
      ...Array.from({ length: 199 }, (_, i) => ({
        op: 'create',
        parentId: folder.id,
        title: `B${i}`,
        url: 'https://example.com/',
      })),
    ];
    const reply = (await call('bookmarks_batch', { operations, stopOnError: false })) as {
      result: BatchResult;
    };
    const outcomes = reply.result.operations;
    expect(outcomes[0]).toMatchObject({ status: 'failed' });
    expect(outcomes.slice(1).every((o) => o.status === 'applied')).toBe(true);
    // Each create's path carries the long title; the later nodes do not fit.
    expect(outcomes[1]!.node!.path).toContain(long);
    expect(outcomes.at(-1)!.node).toBeUndefined();
    expect(new TextEncoder().encode(JSON.stringify(reply.result)).length).toBeLessThan(16 << 20);
  });

  it('checks access again after reading the tree for the size check', async () => {
    let checks = 0;
    const { call, writes, saved } = setup({
      access: async () => {
        if (++checks > 1) {
          throw new AccessDenied('paused', 'the user paused SurfTap');
        }
      },
    });
    expect(
      await call('bookmarks_batch', { operations: [{ op: 'delete', id: '5' }] }),
    ).toMatchObject({ code: 'paused' });
    expect(saved).toEqual([]);
    expect(writes.remove).not.toHaveBeenCalled();
  });

  it('asks the user to confirm a batch of over 200 operations, even when unlocked', async () => {
    const prompts = new Prompts(() => {});
    const { call, writes, pending, titles } = setup({ prompts });
    const operations = Array.from({ length: 201 }, (_, i) => ({
      op: 'create',
      parentId: '2',
      title: `B${i}`,
      url: 'https://example.com/',
    }));
    const reply = call('bookmarks_batch', { operations });
    await vi.waitFor(() => expect(pending).toHaveLength(1));
    expect(prompts.list()[0]!.large).toEqual({
      operations: 201,
      create: 201,
      update: 0,
      move: 0,
      delete: 0,
      removed: 0,
    });
    // Approving needs the confirming click.
    expect(prompts.decide(pending[0]!, { type: 'approve' })).toBe(false);
    expect(writes.create).not.toHaveBeenCalled();
    expect(prompts.decide(pending[0]!, { type: 'approve', confirmed: true })).toBe(true);
    expect(await reply).toMatchObject({ result: { complete: true } });
    expect(await titles('2')).toHaveLength(201);
  });

  /** A folder in Other holding 60 bookmarks, made by a batch small enough
   * to run without asking. */
  async function bigFolder(call: ReturnType<typeof setup>['call']) {
    const operations = [
      { op: 'create', ref: '$big', parentId: '2', title: 'Big' },
      ...Array.from({ length: 60 }, (_, i) => ({
        op: 'create',
        parentId: '$big',
        title: `B${i}`,
        url: 'https://example.com/',
      })),
    ];
    const made = await call('bookmarks_batch', { operations });
    return (made as { result: BatchResult }).result.operations[0]!.node!.id;
  }

  it('counts everything inside deleted folders toward the confirmation', async () => {
    const prompts = new Prompts(() => {});
    const { call, writes, pending } = setup({ prompts });
    const big = await bigFolder(call);
    expect(pending).toEqual([]);
    const reply = call('bookmarks_batch', {
      operations: [{ op: 'delete', id: big, recursive: true }],
    });
    await vi.waitFor(() => expect(pending).toHaveLength(1));
    expect(prompts.list()[0]!.large).toMatchObject({ operations: 1, delete: 1, removed: 61 });
    expect(prompts.list()[0]).toMatchObject({
      targets: ['1 operation: 1 delete'],
      operations: [
        {
          op: 'delete',
          fields: [
            { key: 'id', value: big },
            { key: 'recursive', value: 'true' },
          ],
        },
      ],
    });
    prompts.decide(pending[0]!, { type: 'approve', confirmed: true });
    expect(await reply).toMatchObject({ result: { complete: true } });
    expect(writes.removeTree).toHaveBeenCalledWith(big);
  });

  it('refuses a large batch when it cannot ask the user', async () => {
    const { call, writes } = setup();
    const big = await bigFolder(call);
    expect(
      await call('bookmarks_batch', { operations: [{ op: 'delete', id: big, recursive: true }] }),
    ).toMatchObject({ code: 'approval_required' });
    expect(writes.removeTree).not.toHaveBeenCalled();
  });

  it('refuses to remove more than the user confirmed', async () => {
    const prompts = new Prompts(() => {});
    const { call, writes, pending } = setup({ prompts });
    const big = await bigFolder(call);
    const reply = call('bookmarks_batch', {
      operations: [{ op: 'delete', id: big, recursive: true }],
    });
    await vi.waitFor(() => expect(pending).toHaveLength(1));
    // The folder grows while the card is open.
    await writes.create({ parentId: big, title: 'Late', url: 'https://example.com/' });
    prompts.decide(pending[0]!, { type: 'approve', confirmed: true });
    expect(await reply).toMatchObject({
      code: 'conflict',
      message: expect.stringContaining('now removes 62 items'),
    });
    expect(writes.removeTree).not.toHaveBeenCalled();
  });

  it('checks the size again when it runs without a confirmation', async () => {
    const { call, writes, getTree, saveSnapshot } = setup();
    const big = await bigFolder(call);
    const tool = bundledTools(getTree, writes).get('bookmarks_batch')!;
    await expect(
      tool.run(
        { operations: [{ op: 'delete', id: big, recursive: true }] },
        { saveSnapshot, recheck: async () => {} },
      ),
    ).rejects.toMatchObject({ code: 'conflict' });
    expect(writes.removeTree).not.toHaveBeenCalled();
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
        // Write and delete at the gate, again after the size check, and
        // before each step: the second step's first check fails.
        if (++checks === 7) {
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

  it('changes nothing if the batch would run differently after the snapshot', async () => {
    const { call, writes } = setup({
      onSave: ({ insert }) => insert('2', { id: '50', title: 'Late', url: 'https://late.test/' }),
    });
    expect(
      await call('bookmarks_batch', { operations: [{ op: 'move', id: '7', parentId: '2' }] }),
    ).toMatchObject({ code: 'conflict', message: expect.stringContaining('nothing was changed') });
    expect(writes.move).not.toHaveBeenCalled();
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

  it('does not delete a bookmark edited after the snapshot, which it would lose', async () => {
    const { call, writes } = setup();
    const update = vi.mocked(writes.update).getMockImplementation()!;
    // Sync changes the bookmark's URL while the batch runs; its ID stays.
    vi.mocked(writes.update).mockImplementationOnce(async (id, changes) => {
      await update('7', { url: 'https://synced.test/' });
      return update(id, changes);
    });
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'update', id: '5', title: 'Rust lang' },
          { op: 'delete', id: '7' },
        ],
      }),
    ).toMatchObject({
      result: {
        complete: false,
        operations: [
          { status: 'applied' },
          {
            status: 'failed',
            error: {
              code: 'conflict',
              message:
                '/bar/Dev/Docs does not hold what the batch planned to delete, so it was not deleted',
            },
          },
        ],
      },
    });
    expect(writes.remove).not.toHaveBeenCalled();
  });

  it('does not delete a bookmark moved elsewhere after the snapshot', async () => {
    const { call, writes } = setup();
    const move = vi.mocked(writes.move).getMockImplementation()!;
    // Sync moves the bookmark, say into a folder the user protects.
    vi.mocked(writes.update).mockImplementationOnce(async (id) => {
      await move('7', { parentId: '2' });
      return (await writes.getSubTree(id))[0]!;
    });
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'update', id: '5', title: 'Rust lang' },
          { op: 'delete', id: '7' },
        ],
      }),
    ).toMatchObject({
      result: {
        complete: false,
        operations: [{ status: 'applied' }, { status: 'failed', error: { code: 'conflict' } }],
      },
    });
    expect(writes.remove).not.toHaveBeenCalled();
  });

  it('changes nothing that sync moved, folder and all, into a hidden folder', async () => {
    const { call, writes } = setup({ rootOverrides: [{ id: '2', hidden: true }] });
    const move = vi.mocked(writes.move).getMockImplementation()!;
    // Sync moves the folder holding the targets; each keeps its own parent.
    vi.mocked(writes.update).mockImplementationOnce(async (id) => {
      await move('6', { parentId: '2' });
      return (await writes.getSubTree(id))[0]!;
    });
    const conflict = { status: 'failed', error: { code: 'conflict' } };
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'update', id: '5', title: 'Rust lang' },
          { op: 'update', id: '7', title: 'Hidden now' },
          { op: 'create', parentId: '6', title: 'New', url: 'https://new.test/' },
          { op: 'move', id: '5', parentId: '6' },
          { op: 'delete', id: '7' },
        ],
        stopOnError: false,
      }),
    ).toMatchObject({
      result: {
        complete: false,
        operations: [{ status: 'applied' }, conflict, conflict, conflict, conflict],
      },
    });
    expect(writes.update).toHaveBeenCalledTimes(1);
    expect(writes.create).not.toHaveBeenCalled();
    // The sync move above bypasses the mock; the batch's move never ran.
    expect(writes.move).not.toHaveBeenCalled();
    expect(writes.remove).not.toHaveBeenCalled();
  });

  it('changes nothing in a protected folder that sync moved out of a hidden one', async () => {
    const protectedIds: string[] = [];
    const { call, writes } = setup({ protectedIds, rootOverrides: [{ id: '2', hidden: true }] });
    const move = vi.mocked(writes.move).getMockImplementation()!;
    const create = vi.mocked(writes.create).getMockImplementation()!;
    // Folder P sits in the hidden root, so the tree agents see leaves it out.
    const p = await create({ parentId: '2', title: 'P' });
    protectedIds.push(p.id);
    vi.mocked(writes.update).mockImplementationOnce(async (id) => {
      await move(p.id, { parentId: '1' });
      await move('7', { parentId: p.id });
      return (await writes.getSubTree(id))[0]!;
    });
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'update', id: '5', title: 'Rust lang' },
          { op: 'update', id: '7', title: 'Protected now' },
        ],
      }),
    ).toMatchObject({
      result: {
        complete: false,
        operations: [{ status: 'applied' }, { status: 'failed', error: { code: 'conflict' } }],
      },
    });
    expect(writes.update).toHaveBeenCalledTimes(1);
  });

  it('changes nothing in a folder the user protects while the batch runs', async () => {
    const protectedIds: string[] = [];
    const { call, writes } = setup({ protectedIds });
    const update = vi.mocked(writes.update).getMockImplementation()!;
    vi.mocked(writes.update).mockImplementationOnce(async (id, changes) => {
      protectedIds.push('6');
      return update(id, changes);
    });
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'update', id: '5', title: 'Rust lang' },
          { op: 'update', id: '7', title: 'Protected now' },
        ],
      }),
    ).toMatchObject({
      result: {
        operations: [{ status: 'applied' }, { status: 'failed', error: { code: 'conflict' } }],
      },
    });
    expect(writes.update).toHaveBeenCalledTimes(1);
  });

  it('reads no ancestors when nothing is protected or hidden', async () => {
    const { call, writes } = setup();
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'create', ref: '$a', parentId: '1', title: 'A' },
          { op: 'create', parentId: '$a', title: 'B', url: 'https://b.test/' },
          { op: 'update', id: '5', title: 'Rust lang' },
        ],
      }),
    ).toMatchObject({ result: { complete: true } });
    expect(writes.get).not.toHaveBeenCalled();
  });

  it('deletes what an earlier step stored as the browser normalized it', async () => {
    const { call, writes } = setup();
    const update = vi.mocked(writes.update).getMockImplementation()!;
    // Like Chromium, the browser adds the slash an origin-only URL lacks.
    vi.mocked(writes.update).mockImplementation(async (id, changes) =>
      update(id, { ...changes, ...(changes.url && { url: `${changes.url}/` }) }),
    );
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'update', id: '7', url: 'https://example.com' },
          { op: 'delete', id: '6', recursive: true },
        ],
      }),
    ).toMatchObject({ result: { complete: true } });
    expect(writes.removeTree).toHaveBeenCalledWith('6');
  });

  it('still refuses a delete when sync changes what an earlier step stored', async () => {
    const { call, writes } = setup();
    const update = vi.mocked(writes.update).getMockImplementation()!;
    vi.mocked(writes.update).mockImplementationOnce(async (id, changes) => {
      const stored = await update(id, changes);
      await update('7', { url: 'https://synced.test/' });
      return stored;
    });
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'update', id: '7', url: 'https://example.com/' },
          { op: 'delete', id: '6', recursive: true },
        ],
      }),
    ).toMatchObject({
      result: {
        operations: [{ status: 'applied' }, { status: 'failed', error: { code: 'conflict' } }],
      },
    });
    expect(writes.removeTree).not.toHaveBeenCalled();
  });

  it('does not delete a folder holding one the user protects while the batch runs', async () => {
    const protectedIds: string[] = [];
    const { call, writes } = setup({ protectedIds });
    const create = vi.mocked(writes.create).getMockImplementation()!;
    const f = await create({ parentId: '2', title: 'F' });
    const p = await create({ parentId: f.id, title: 'P' });
    const update = vi.mocked(writes.update).getMockImplementation()!;
    vi.mocked(writes.update).mockImplementationOnce(async (id, changes) => {
      protectedIds.push(p.id);
      return update(id, changes);
    });
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'update', id: '5', title: 'Rust lang' },
          { op: 'delete', id: f.id, recursive: true },
        ],
      }),
    ).toMatchObject({
      result: {
        operations: [{ status: 'applied' }, { status: 'failed', error: { code: 'conflict' } }],
      },
    });
    expect(writes.removeTree).not.toHaveBeenCalled();
  });

  it.each([
    ['renames it', { op: 'update', id: '7', title: 'Renamed' }],
    ['moves it', { op: 'move', id: '7', parentId: '6', index: 0 }],
  ])('does not delete a bookmark sync edited before a step that %s', async (_, op) => {
    const { call, writes } = setup();
    const update = vi.mocked(writes.update).getMockImplementation()!;
    // Sync changes the URL after the snapshot, before the step below.
    vi.mocked(writes.update).mockImplementationOnce(async (id, changes) => {
      const stored = await update(id, changes);
      await update('7', { url: 'https://synced.test/' });
      return stored;
    });
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'update', id: '5', title: 'Rust lang' },
          op,
          { op: 'delete', id: '6', recursive: true },
        ],
      }),
    ).toMatchObject({
      result: {
        operations: [
          { status: 'applied' },
          { status: 'applied' },
          { status: 'failed', error: { code: 'conflict' } },
        ],
      },
    });
    expect(writes.removeTree).not.toHaveBeenCalled();
  });

  it('does not delete what a failed update meant to change, whatever an earlier one wrote', async () => {
    let failRead = false;
    const { call, writes } = setup({ protectedIds: ['3'] });
    const get = vi.mocked(writes.get).getMockImplementation()!;
    vi.mocked(writes.get).mockImplementation(async (id) => {
      if (failRead) {
        failRead = false;
        throw new Error('the browser could not read bookmarks');
      }
      return get(id);
    });
    const update = vi.mocked(writes.update).getMockImplementation()!;
    vi.mocked(writes.update).mockImplementationOnce(async (id, changes) => {
      failRead = true; // The second update's check fails before it writes.
      return update(id, changes);
    });
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'update', id: '7', title: 'A' },
          { op: 'update', id: '7', title: 'B' },
          { op: 'delete', id: '7' },
        ],
        stopOnError: false,
      }),
    ).toMatchObject({
      result: {
        operations: [
          { status: 'applied' },
          { status: 'failed' },
          { status: 'failed', error: { code: 'conflict' } },
        ],
      },
    });
    expect(writes.remove).not.toHaveBeenCalled();
  });

  it('deletes a bookmark an earlier step moved as planned', async () => {
    const { call, writes } = setup();
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'create', ref: '$f', parentId: '2', title: 'Archive' },
          { op: 'move', id: '7', parentId: '$f' },
          { op: 'delete', id: '7' },
        ],
      }),
    ).toMatchObject({ result: { complete: true } });
    expect(writes.remove).toHaveBeenCalledWith('7');
  });

  it('deletes a folder whose contents earlier steps changed as planned', async () => {
    const { call, writes } = setup();
    expect(
      await call('bookmarks_batch', {
        operations: [
          { op: 'update', id: '7', title: 'Renamed' },
          { op: 'create', ref: '$n', parentId: '6', title: 'New', url: 'https://new.test/' },
          { op: 'delete', id: '6', recursive: true },
        ],
      }),
    ).toMatchObject({ result: { complete: true } });
    expect(writes.removeTree).toHaveBeenCalledWith('6');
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
