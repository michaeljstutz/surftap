import { describe, expect, it } from 'vite-plus/test';
import { protect, type TreeNode } from './bookmarks';
import { setup } from './testing/fake-bookmarks';

describe('protected folders', () => {
  it('are left out of every read', async () => {
    const { call } = setup({ protectedIds: ['6'] });
    const tree = await call('bookmarks_get_tree', {});
    expect(JSON.stringify(tree)).not.toMatch(/Dev|Docs|"6"|"7"/);
    expect(tree).toMatchObject({ result: { nodes: [{ id: '1', childCount: 1 }, {}, {}] } });
    for (const ids of [['6'], ['7']]) {
      expect(await call('bookmarks_get', { ids })).toMatchObject({ code: 'not_found' });
    }
    expect(await call('bookmarks_get_children', { folderId: '6' })).toMatchObject({
      code: 'not_found',
    });
    expect(await call('bookmarks_get_children', { path: '/bar/Dev' })).toMatchObject({
      code: 'not_found',
    });
    expect(await call('bookmarks_search', { query: 'docs' })).toMatchObject({
      result: { nodes: [] },
    });
  });

  it('cannot be changed, moved into, or changed inside', async () => {
    const { call, writes } = setup({ protectedIds: ['6'] });
    for (const [tool, args] of [
      ['bookmarks_update', { id: '6', title: 'x' }],
      ['bookmarks_update', { id: '7', title: 'x' }],
      ['bookmarks_create', { parentId: '6', title: 'x' }],
      ['bookmarks_move', { id: '5', parentId: '6' }],
      ['bookmarks_move', { id: '6', parentId: '2' }],
      ['bookmarks_delete', { id: '6', recursive: true }],
      ['bookmarks_batch', { operations: [{ op: 'create', parentId: '6', title: 'x' }] }],
    ] as const) {
      expect(await call(tool, args), `${tool} ${JSON.stringify(args)}`).toMatchObject({
        code: 'not_found',
      });
    }
    expect(writes.update).not.toHaveBeenCalled();
    expect(writes.create).not.toHaveBeenCalled();
    expect(writes.move).not.toHaveBeenCalled();
  });

  it('keep the folders holding them from being deleted, but not moved or renamed', async () => {
    const protectedIds: string[] = [];
    const { call, writes } = setup({ protectedIds });
    const outer = await call('bookmarks_create', { parentId: '2', title: 'Outer' });
    const outerId = (outer as { result: { node: { id: string } } }).result.node.id;
    const inner = await call('bookmarks_create', { parentId: outerId, title: 'Private' });
    protectedIds.push((inner as { result: { node: { id: string } } }).result.node.id);

    // Looks empty to agents, yet deleting it would remove the protected one.
    expect(await call('bookmarks_get', { ids: [outerId] })).toMatchObject({
      result: { nodes: [{ childCount: 0 }] },
    });
    for (const recursive of [false, true]) {
      expect(await call('bookmarks_delete', { id: outerId, recursive })).toMatchObject({
        code: 'read_only',
        message: expect.stringContaining('holds a folder the user protected'),
      });
    }
    expect(
      await call('bookmarks_batch', {
        operations: [{ op: 'delete', id: outerId, recursive: true }],
      }),
    ).toMatchObject({ code: 'read_only', message: expect.stringContaining('protected') });
    expect(writes.remove).not.toHaveBeenCalled();
    expect(writes.removeTree).not.toHaveBeenCalled();

    expect(await call('bookmarks_update', { id: outerId, title: 'Renamed' })).toMatchObject({
      type: 'call_result',
    });
    expect(await call('bookmarks_move', { id: outerId, parentId: '1' })).toMatchObject({
      type: 'call_result',
    });
  });

  it('stay protected through a batch that renames or moves their parent', async () => {
    const protectedIds: string[] = [];
    const { call, writes } = setup({ protectedIds });
    const id = (result: unknown) => (result as { result: { node: { id: string } } }).result.node.id;
    const outerId = id(await call('bookmarks_create', { parentId: '2', title: 'Outer' }));
    const innerId = id(await call('bookmarks_create', { parentId: outerId, title: 'Private' }));
    protectedIds.push(innerId);
    for (const first of [
      { op: 'update', id: outerId, title: 'Renamed' },
      { op: 'move', id: outerId, parentId: '1' },
    ]) {
      for (const second of [
        { op: 'update', id: innerId, title: 'x' },
        { op: 'move', id: '5', parentId: innerId },
      ]) {
        expect(
          await call('bookmarks_batch', { operations: [first, second] }),
          JSON.stringify([first, second]),
        ).toMatchObject({ code: 'not_found' });
      }
    }
    expect(writes.update).not.toHaveBeenCalled();
    expect(writes.move).not.toHaveBeenCalled();
  });

  it('take effect on changes waiting for their snapshot', async () => {
    const protectedIds: string[] = [];
    const { call, writes } = setup({ protectedIds, onSave: () => protectedIds.push('6') });
    for (const [tool, args] of [
      ['bookmarks_update', { id: '6', title: 'x' }],
      ['bookmarks_move', { id: '5', parentId: '6' }],
    ] as const) {
      protectedIds.length = 0;
      expect(await call(tool, args), tool).toMatchObject({ code: 'not_found' });
    }
    protectedIds.length = 0;
    expect(
      await call('bookmarks_batch', { operations: [{ op: 'update', id: '7', title: 'x' }] }),
    ).toMatchObject({ code: 'conflict', message: expect.stringContaining('nothing was changed') });
    expect(writes.update).not.toHaveBeenCalled();
    expect(writes.move).not.toHaveBeenCalled();
  });

  it('are not named when protected while a delete inside them saves its snapshot', async () => {
    const protectedIds: string[] = [];
    const { call, writes } = setup({ protectedIds, onSave: () => protectedIds.push('6') });
    for (const [tool, args] of [
      ['bookmarks_delete', { id: '7' }],
      ['bookmarks_batch', { operations: [{ op: 'delete', id: '7' }] }],
    ] as const) {
      protectedIds.length = 0;
      const result = await call(tool, args);
      expect(result, tool).toMatchObject({ type: 'call_error' });
      expect(JSON.stringify(result), tool).not.toMatch(/Dev|Docs/);
    }
    expect(writes.remove).not.toHaveBeenCalled();
  });

  it('are not named in paths of items moved out of them while a snapshot saves', async () => {
    const protectedIds: string[] = [];
    let outerId = '';
    let subId = '';
    const { call, writes } = setup({
      protectedIds,
      onSave: (browser) => {
        void browser.writes.move(subId, { parentId: '1' });
        protectedIds.push(outerId);
      },
    });
    const id = (result: unknown) => (result as { result: { node: { id: string } } }).result.node.id;
    outerId = id(await call('bookmarks_create', { parentId: '2', title: 'Outer' }));
    subId = id(await call('bookmarks_create', { parentId: outerId, title: 'Sub' }));
    const leafId = id(
      await call('bookmarks_create', { parentId: subId, title: 'Leaf', url: 'https://l.test/' }),
    );

    const updated = await call('bookmarks_update', { id: leafId, title: 'Renamed' });
    expect(updated).toMatchObject({ result: { node: { path: '/bar/Sub/Renamed' } } });
    expect(JSON.stringify(updated)).not.toContain('Outer');

    protectedIds.length = 0;
    await writes.move(subId, { parentId: outerId });
    const deleted = await call('bookmarks_delete', { id: subId, recursive: true });
    expect(deleted).toMatchObject({
      code: 'conflict',
      message: expect.stringMatching(/^\/bar\/Sub /),
    });
    expect(JSON.stringify(deleted)).not.toContain('Outer');
  });

  it('are not deleted after moving into a folder while its snapshot saves', async () => {
    const protectedIds: string[] = [];
    let outerId = '';
    const { call, writes } = setup({
      protectedIds,
      onSave: (browser) => {
        void browser.writes.move('6', { parentId: outerId });
        protectedIds.push('6');
      },
    });
    const id = (result: unknown) => (result as { result: { node: { id: string } } }).result.node.id;
    outerId = id(await call('bookmarks_create', { parentId: '2', title: 'Outer' }));
    await call('bookmarks_create', { parentId: outerId, title: 'A', url: 'https://a.test/' });
    expect(await call('bookmarks_delete', { id: outerId, recursive: true })).toMatchObject({
      code: 'read_only',
    });
    expect(writes.removeTree).not.toHaveBeenCalled();
  });

  it('count toward positions in their folder', async () => {
    const { call } = setup({ protectedIds: ['6'] });
    expect(await call('bookmarks_get', { ids: ['1'] })).toMatchObject({
      result: { nodes: [{ childCount: 1 }] },
    });
    expect(
      await call('bookmarks_create', {
        parentId: '1',
        title: 'Last',
        url: 'https://l.test/',
        index: 2,
      }),
    ).toMatchObject({ result: { node: { index: 2 } } });
    expect(
      await call('bookmarks_create', {
        parentId: '1',
        title: 'Past',
        url: 'https://p.test/',
        index: 4,
      }),
    ).toMatchObject({ code: 'invalid_args' });
  });

  it('leave a stand-in in snapshots', async () => {
    const { call, saved } = setup({ protectedIds: ['6'] });
    await call('bookmarks_export_snapshot', {});
    const nodes = saved[0]!.nodes;
    expect(nodes.find((n) => n.id === '6')).toEqual({
      id: '6',
      parentId: '1',
      index: 1,
      kind: 'folder',
      title: '',
      path: '/bar/""',
      childCount: 0,
      protected: true,
    });
    expect(nodes.some((n) => n.id === '7')).toBe(false);
    expect(nodes.filter((n) => n.protected)).toHaveLength(1);
  });

  it('cannot be top-level folders, bookmarks, or separators', () => {
    const tree: TreeNode[] = [
      {
        id: '0',
        title: '',
        children: [
          {
            id: '1',
            title: 'Bar',
            folderType: 'bookmarks-bar',
            children: [
              { id: '5', title: 'Rust', url: 'https://rust-lang.org/' },
              { id: '9', title: '', type: 'separator' },
            ],
          },
        ],
      },
    ];
    expect(protect(tree, ['0', '1', '5', '9'])).toEqual(tree);
  });
});
