import { describe, expect, it, vi } from 'vite-plus/test';
import { AccessDenied } from './access';
import { applyPolicy, Bookmarks } from './bookmarks';
import { Prompts } from './prompts';
import type { FolderLimits } from './protocol';
import { setup } from './testing/fake-bookmarks';

const refused = { type: 'call_error', code: 'not_offered' };
const done = { type: 'call_result' };
const web = 'https://x.test/';

type Call = [tool: string, args: object];

describe('folder limits', () => {
  it.each<[string, Call, object]>([
    ['create in the folder', ['bookmarks_create', { parentId: '6', title: 'x' }], done],
    ['create outside', ['bookmarks_create', { parentId: '1', title: 'x' }], refused],
    ['update inside', ['bookmarks_update', { id: '7', title: 'x' }], done],
    ['update outside', ['bookmarks_update', { id: '5', title: 'x' }], refused],
    ['update the folder itself', ['bookmarks_update', { id: '6', title: 'x' }], refused],
    ['move within', ['bookmarks_move', { id: '7', index: 0 }], done],
    ['move in', ['bookmarks_move', { id: '5', parentId: '6' }], refused],
    ['move out', ['bookmarks_move', { id: '7', parentId: '1' }], refused],
    ['move the folder itself', ['bookmarks_move', { id: '6', parentId: '2' }], refused],
    ['delete inside', ['bookmarks_delete', { id: '7' }], done],
    ['delete outside', ['bookmarks_delete', { id: '5' }], refused],
    ['delete the folder itself', ['bookmarks_delete', { id: '6', recursive: true }], refused],
  ])('%s', async (_, [tool, args], expected) => {
    const { call, saved } = setup({ folderLimits: { write: ['6'], delete: ['6'] } });
    expect(await call(tool, args)).toMatchObject(expected);
    if (expected === refused) {
      expect(saved).toEqual([]);
    }
    const op = { op: tool.replace('bookmarks_', ''), ...args };
    const batch = setup({ folderLimits: { write: ['6'], delete: ['6'] } });
    expect(await batch.call('bookmarks_batch', { operations: [op] })).toMatchObject(expected);
  });

  it('reach every level below a chosen folder, and between chosen folders', async () => {
    const { call, writes } = setup({ folderLimits: { write: ['6', '2'] } });
    const inner = await writes.create({ parentId: '6', title: 'Inner' });
    const deep = await writes.create({ parentId: inner.id, title: 'Deep', url: web });
    expect(await call('bookmarks_update', { id: deep.id, title: 'y' })).toMatchObject(done);
    expect(await call('bookmarks_move', { id: deep.id, parentId: '2' })).toMatchObject(done);
  });

  it('apply to each capability on its own, and an empty list allows nothing', async () => {
    const { call } = setup({ folderLimits: { write: [] } });
    expect(await call('bookmarks_create', { parentId: '6', title: 'x' })).toMatchObject(refused);
    expect(await call('bookmarks_delete', { id: '5' })).toMatchObject(done);
    expect(await call('bookmarks_get_tree', {})).toMatchObject(done);
  });

  it('allow nothing once the chosen folder is gone', async () => {
    const { call } = setup({ folderLimits: { write: ['gone'] } });
    expect(await call('bookmarks_create', { parentId: '6', title: 'x' })).toMatchObject(refused);
  });

  it('keep items from being moved to where they could be deleted', async () => {
    const { call, writes } = setup({ folderLimits: { delete: ['6'] } });
    expect(await call('bookmarks_move', { id: '5', parentId: '6' })).toMatchObject({
      ...refused,
      message: expect.stringContaining('cannot be moved into them'),
    });
    const operations = [
      { op: 'create', ref: '$new', parentId: '2', title: 'x' },
      { op: 'move', id: '$new', parentId: '6' },
    ];
    expect(await call('bookmarks_batch', { operations })).toMatchObject(refused);
    expect(writes.move).not.toHaveBeenCalled();
    expect(writes.create).not.toHaveBeenCalled();
    expect(await call('bookmarks_move', { id: '7', index: 0 })).toMatchObject(done);
    expect(await call('bookmarks_move', { id: '7', parentId: '1' })).toMatchObject(done);
  });

  it('refuse a whole batch that reaches outside, naming the operation', async () => {
    const { call, writes, saved } = setup({ folderLimits: { write: ['6'] } });
    const operations = [
      { op: 'create', ref: '$sub', parentId: '6', title: 'Sub' },
      { op: 'move', id: '7', parentId: '$sub' },
      { op: 'create', parentId: '1', title: 'x' },
    ];
    expect(await call('bookmarks_batch', { operations })).toMatchObject({
      ...refused,
      message: expect.stringMatching(/^operations\[2\] \(create\): /),
    });
    expect(await call('bookmarks_batch', { operations, dryRun: true })).toMatchObject(refused);
    expect(writes.create).not.toHaveBeenCalled();
    expect(saved).toEqual([]);
    expect(await call('bookmarks_batch', { operations: operations.slice(0, 2) })).toMatchObject({
      result: { complete: true },
    });
  });

  it('never prompt outside, and prompt as usual inside', async () => {
    const { call, pending } = setup({
      folderLimits: { write: ['6'] },
      prompts: new Prompts(() => {}),
      access: async () => {
        throw new AccessDenied('approval_required', 'ask');
      },
    });
    expect(await call('bookmarks_update', { id: '5', title: 'x' })).toMatchObject(refused);
    expect(
      await call('bookmarks_batch', { operations: [{ op: 'update', id: '5', title: 'x' }] }),
    ).toMatchObject(refused);
    expect(pending).toEqual([]);
    void call('bookmarks_update', { id: '7', title: 'x' });
    await vi.waitFor(() => expect(pending).toHaveLength(1));
  });

  it('answer alike for outside, unknown, and protected IDs', async () => {
    const { call } = setup({ folderLimits: { write: ['2', '6', '7'] }, protectedIds: ['6'] });
    const replies = await Promise.all(
      ['5', '99', '6', '7'].flatMap((id) => [
        call('bookmarks_update', { id, title: 'x' }),
        call('bookmarks_create', { parentId: id, title: 'x' }),
      ]),
    );
    expect(replies[0]).toMatchObject(refused);
    expect(new Set(replies.map((reply) => JSON.stringify(reply)))).toHaveLength(1);
    expect(JSON.stringify(replies)).not.toMatch(/Rust|Dev|Docs|\/bar/);
  });

  it('do not show before the gate whether an operation with no limit would work', async () => {
    const { call } = setup({
      folderLimits: { write: ['6'] },
      access: async () => {
        throw new AccessDenied('locked', 'locked');
      },
    });
    const probe = (id: string) =>
      call('bookmarks_batch', {
        operations: [
          { op: 'delete', id },
          { op: 'update', id: '5', title: 'x' },
        ],
      });
    expect(await probe('7')).toMatchObject(refused);
    expect(await probe('99')).toEqual(await probe('7'));
  });

  it('do not reopen read-only or hidden top-level folders', async () => {
    const managed = setup({ folderLimits: { write: ['3'] } });
    expect(await managed.call('bookmarks_create', { parentId: '3', title: 'x' })).toMatchObject({
      code: 'read_only',
    });
    const hidden = setup({
      folderLimits: { write: ['2'] },
      rootOverrides: [{ id: '2', hidden: true }],
    });
    expect(await hidden.call('bookmarks_create', { parentId: '2', title: 'x' })).toMatchObject(
      refused,
    );
  });

  it('take effect on changes waiting for approval or for their backup', async () => {
    const folderLimits: FolderLimits = { write: ['6'], delete: ['6'] };
    const prompts = new Prompts(() => {});
    const asked = setup({
      folderLimits,
      prompts,
      access: async (_, approved) => {
        if (!approved) {
          throw new AccessDenied('approval_required', 'ask');
        }
      },
    });
    const waiting = asked.call('bookmarks_update', { id: '7', title: 'x' });
    await vi.waitFor(() => expect(prompts.list()).toHaveLength(1));
    folderLimits.write = [];
    prompts.decide(prompts.list()[0]!.requestId, { type: 'approve' });
    expect(await waiting).toMatchObject(refused);
    expect(asked.writes.update).not.toHaveBeenCalled();

    const { call, writes } = setup({
      folderLimits,
      onSave: () => {
        folderLimits.write = [];
        folderLimits.delete = [];
      },
    });
    for (const [tool, args] of [
      ['bookmarks_update', { id: '7', title: 'x' }],
      ['bookmarks_move', { id: '7', index: 0 }],
      ['bookmarks_delete', { id: '7' }],
      ['bookmarks_batch', { operations: [{ op: 'update', id: '7', title: 'x' }] }],
    ] as const) {
      Object.assign(folderLimits, { write: ['6'], delete: ['6'] });
      expect(await call(tool, args), tool).toMatchObject(refused);
    }
    expect(writes.update).not.toHaveBeenCalled();
    expect(writes.move).not.toHaveBeenCalled();
    expect(writes.remove).not.toHaveBeenCalled();
  });

  it.each([
    [
      'the user narrows them',
      (limits: FolderLimits) => {
        limits.write = ['2'];
      },
    ],
    ['sync moves the folder out', (_: FolderLimits, moveOut: () => Promise<unknown>) => moveOut()],
  ])('stop a batch when %s partway, whatever stopOnError says', async (_, change) => {
    const folderLimits: FolderLimits = { write: ['6'] };
    const { call, writes } = setup({ folderLimits });
    const sub = await writes.create({ parentId: '6', title: 'Sub' });
    const create = vi.mocked(writes.create).getMockImplementation()!;
    vi.mocked(writes.create)
      .mockClear()
      .mockImplementationOnce(async (details) => {
        const created = await create(details);
        await change(folderLimits, () => writes.move(sub.id, { parentId: '1' }));
        return created;
      });
    const operations = ['A', 'B', 'C'].map((title) => ({
      op: 'create',
      parentId: sub.id,
      title,
      url: web,
    }));
    expect(await call('bookmarks_batch', { operations, stopOnError: false })).toMatchObject({
      result: {
        complete: false,
        operations: [{ status: 'applied' }, { status: 'failed', error: { code: 'not_offered' } }],
      },
    });
    expect(writes.create).toHaveBeenCalledTimes(1);
  });

  it('are reported without folders that allow nothing', async () => {
    const { getTree } = setup();
    const report = async (policy: Parameters<typeof applyPolicy>[1]) =>
      new Bookmarks(applyPolicy(await getTree(), policy)).visibleLimits();
    expect(await report({})).toEqual({});
    expect(await report({ folderLimits: { write: ['6', '2', '3', '5', 'gone'] } })).toEqual({
      write: ['6', '2'],
    });
    expect(
      await report({
        folderLimits: { write: ['6'], delete: ['2'] },
        protectedFolders: ['6'],
        rootOverrides: [{ id: '2', hidden: true }],
      }),
    ).toEqual({ write: [], delete: [] });
  });
});
