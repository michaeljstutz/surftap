import { describe, expect, it, vi } from 'vite-plus/test';
import { fakeBrowser, setup } from './testing/fake-bookmarks';
import { bundledTools } from './tools';

describe('mutation tools', () => {
  it('need write access, or delete access to delete', () => {
    const tools = bundledTools(async () => [], fakeBrowser().writes);
    for (const name of ['bookmarks_create', 'bookmarks_update', 'bookmarks_move']) {
      expect(tools.get(name)!.capability, name).toBe('write');
    }
    expect(tools.get('bookmarks_delete')!.capability).toBe('delete');
  });

  it('create bookmarks and folders without a snapshot', async () => {
    const { call, saved } = setup();
    expect(
      await call('bookmarks_create', {
        parentId: '1',
        title: 'Crates',
        url: 'https://crates.io/',
        index: 0,
      }),
    ).toMatchObject({
      type: 'call_result',
      result: {
        node: { id: '100', parentId: '1', index: 0, kind: 'bookmark', path: '/bar/Crates' },
      },
    });
    const folder = await call('bookmarks_create', { parentId: '2', title: 'a/b' });
    expect(folder).toMatchObject({
      result: { node: { kind: 'folder', path: '/other/a\\/b', childCount: 0 } },
    });
    expect(folder).not.toHaveProperty('result.snapshotId');
    expect(saved).toEqual([]);
  });

  it('refuse bad creates before calling the browser', async () => {
    const { call, writes } = setup();
    const create = (args: object) =>
      call('bookmarks_create', { parentId: '1', title: 'x', ...args });
    expect(await create({ url: 'javascript:alert(1)' })).toMatchObject({
      code: 'invalid_args',
      message: 'url must be http or https, not javascript:',
    });
    expect(await create({ url: 'not a url' })).toMatchObject({ code: 'invalid_args' });
    expect(await create({ index: 3 })).toMatchObject({
      code: 'invalid_args',
      message: 'index 3 is past the end of /bar (last index 2)',
    });
    expect(await create({ parentId: '5' })).toMatchObject({ code: 'invalid_args' });
    expect(await create({ parentId: '3' })).toMatchObject({ code: 'read_only' });
    expect(await create({ parentId: '0' })).toMatchObject({ code: 'not_found' });
    expect(await create({ path: '/bar' })).toMatchObject({ code: 'invalid_args' });
    expect(writes.create).not.toHaveBeenCalled();
  });

  it('snapshot the tree before an update', async () => {
    const { call, saved } = setup();
    expect(await call('bookmarks_update', { id: '5', title: 'Rust Lang' })).toMatchObject({
      result: {
        node: { id: '5', title: 'Rust Lang', path: '/bar/Rust Lang' },
        snapshotId: 'snap_1',
      },
    });
    expect(saved[0]!.nodes).toContainEqual(expect.objectContaining({ id: '5', title: 'Rust' }));
    expect(await call('bookmarks_update', { id: '6', title: 'Code' })).toMatchObject({
      result: { node: { path: '/bar/Code', childCount: 1 } },
    });
  });

  it('refuse bad updates without a snapshot', async () => {
    const { call, writes, saved } = setup();
    expect(await call('bookmarks_update', { id: '5' })).toMatchObject({ code: 'invalid_args' });
    expect(await call('bookmarks_update', { id: '1', title: 'x' })).toMatchObject({
      code: 'read_only',
      message: '/bar is a root and cannot be changed',
    });
    expect(await call('bookmarks_update', { id: '8', title: 'x' })).toMatchObject({
      code: 'read_only',
    });
    expect(await call('bookmarks_update', { id: '6', url: 'https://x.test/' })).toMatchObject({
      code: 'invalid_args',
      message: '/bar/Dev is a folder, which has no URL',
    });
    expect(await call('bookmarks_update', { id: '5', url: 'file:///etc/passwd' })).toMatchObject({
      code: 'invalid_args',
    });
    expect(await call('bookmarks_update', { id: '99', title: 'x' })).toMatchObject({
      code: 'not_found',
    });
    expect(writes.update).not.toHaveBeenCalled();
    expect(saved).toEqual([]);
  });

  it('move items between and within folders', async () => {
    const { call, saved } = setup();
    expect(await call('bookmarks_move', { id: '6', parentId: '2' })).toMatchObject({
      result: { node: { id: '6', parentId: '2', path: '/other/Dev' }, snapshotId: 'snap_1' },
    });
    expect(await call('bookmarks_move', { id: '5', index: 0 })).toMatchObject({
      result: { node: { parentId: '1', index: 0 } },
    });
    expect(saved).toHaveLength(2);
  });

  it('refuse to move a folder into itself, roots, or read-only folders', async () => {
    const { call, writes } = setup();
    expect(await call('bookmarks_move', { id: '6', parentId: '6' })).toMatchObject({
      code: 'invalid_args',
      message: 'cannot move /bar/Dev into itself or a folder inside it',
    });
    const inner = await call('bookmarks_create', { parentId: '6', title: 'Inner' });
    expect(inner).toMatchObject({ result: { node: { id: '100' } } });
    expect(await call('bookmarks_move', { id: '6', parentId: '100' })).toMatchObject({
      code: 'invalid_args',
    });
    expect(await call('bookmarks_move', { id: '1', parentId: '2' })).toMatchObject({
      code: 'read_only',
    });
    expect(await call('bookmarks_move', { id: '5', parentId: '3' })).toMatchObject({
      code: 'read_only',
    });
    expect(await call('bookmarks_move', { id: '5' })).toMatchObject({ code: 'invalid_args' });
    expect(await call('bookmarks_move', { id: '5', parentId: '2', index: 1 })).toMatchObject({
      code: 'invalid_args',
    });
    expect(writes.move).not.toHaveBeenCalled();
  });

  it('delete items, and folders with children only when recursive', async () => {
    const { call, writes, saved, getTree } = setup();
    expect(await call('bookmarks_delete', { id: '6' })).toMatchObject({
      code: 'not_empty',
      message: 'childCount 1: pass recursive: true to delete /bar/Dev and everything in it',
    });
    expect(saved).toEqual([]);
    expect(await call('bookmarks_delete', { id: '6', recursive: true })).toMatchObject({
      result: { node: { id: '6', path: '/bar/Dev', childCount: 1 }, snapshotId: 'snap_1' },
    });
    expect(writes.removeTree).toHaveBeenCalledWith('6');
    expect(await call('bookmarks_delete', { id: '5' })).toMatchObject({
      result: { node: { id: '5', url: 'https://rust-lang.org/' }, snapshotId: 'snap_2' },
    });
    expect(writes.remove).toHaveBeenCalledWith('5');
    expect((await getTree())[0]!.children![0]!.children).toEqual([]);
    expect(await call('bookmarks_delete', { id: '2' })).toMatchObject({ code: 'read_only' });
  });

  for (const firefox of [false, true]) {
    it(`move to a final index within a folder in ${firefox ? 'Firefox' : 'Chromium'}`, async () => {
      const { call, titles, writes } = setup({ firefox });
      const folder = firefox ? 'unfiled_____' : '2';
      for (const title of ['A', 'B', 'C']) {
        await call('bookmarks_create', { parentId: folder, title, url: 'https://a.test/' });
      }
      const move = async (index?: number) =>
        call('bookmarks_move', { id: '100', parentId: folder, ...(index != null && { index }) });
      expect(await move(1)).toMatchObject({ result: { node: { id: '100', index: 1 } } });
      expect(await titles(folder)).toEqual(['B', 'A', 'C']);
      expect(writes.move).toHaveBeenLastCalledWith('100', {
        parentId: folder,
        index: firefox ? 1 : 2,
      });
      expect(await move(0)).toMatchObject({ result: { node: { index: 0 } } });
      expect(await titles(folder)).toEqual(['A', 'B', 'C']);
      expect(await move(2)).toMatchObject({ result: { node: { index: 2 } } });
      expect(await titles(folder)).toEqual(['B', 'C', 'A']);
      await move(0);
      expect(await move()).toMatchObject({ result: { node: { index: 2 } } });
      expect(await titles(folder)).toEqual(['B', 'C', 'A']);
      expect(await move(3)).toMatchObject({
        code: 'invalid_args',
        message: expect.stringContaining('(last index 2)'),
      });
    });
  }

  it('treat Firefox separators as items without a title or URL', async () => {
    const { call, saved, titles } = setup({ firefox: true });
    expect(await call('bookmarks_update', { id: 'sep', title: 'x' })).toMatchObject({
      code: 'invalid_args',
      message: '/bar/"" is a separator, which has no title or URL',
    });
    expect(saved).toEqual([]);
    expect(
      await call('bookmarks_create', { parentId: 'sep', title: 'x', url: 'https://a.test/' }),
    ).toMatchObject({ code: 'invalid_args' });
    expect(await call('bookmarks_move', { id: 'sep', parentId: 'unfiled_____' })).toMatchObject({
      result: { node: { id: 'sep', kind: 'separator', path: '/other/""' } },
    });
    expect(await call('bookmarks_delete', { id: 'sep' })).toMatchObject({
      result: { node: { kind: 'separator' }, snapshotId: 'snap_2' },
    });
    expect(await titles('unfiled_____')).toEqual([]);
  });

  it('delete nothing if the folder changed while the snapshot was saved', async () => {
    const { call, writes } = setup({
      onSave: ({ insert }) => insert('6', { id: '50', title: 'Late', url: 'https://late.test/' }),
    });
    expect(await call('bookmarks_delete', { id: '6', recursive: true })).toMatchObject({
      code: 'conflict',
      message:
        '/bar/Dev changed while the snapshot was saved; nothing was deleted, so read it again and retry',
    });
    expect(writes.removeTree).not.toHaveBeenCalled();
  });

  it('delete nothing if the bookmark itself changed while the snapshot was saved', async () => {
    const { call, writes } = setup({
      onSave: () => void writes.update('5', { url: 'https://changed.test/' }),
    });
    expect(await call('bookmarks_delete', { id: '5' })).toMatchObject({ code: 'conflict' });
    expect(writes.remove).not.toHaveBeenCalled();
  });

  it('describe a node that moved to a new folder during the snapshot', async () => {
    const reparent = (browser: ReturnType<typeof fakeBrowser>) => {
      browser.insert('2', { id: '60', title: 'New', children: [] });
      void browser.writes.move('5', { parentId: '60' });
    };
    const { call } = setup({ onSave: reparent });
    expect(await call('bookmarks_update', { id: '5', title: 'Renamed' })).toMatchObject({
      result: {
        node: { id: '5', parentId: '60', path: '/other/New/Renamed' },
        snapshotId: 'snap_1',
      },
    });

    // One read before the snapshot and one after it; the node then lands in
    // a folder neither saw.
    const unreadable = setup({ readsAllowed: 2 });
    vi.mocked(unreadable.writes.update).mockResolvedValueOnce({
      id: '5',
      parentId: '60',
      index: 0,
      title: 'Renamed',
    });
    expect(await unreadable.call('bookmarks_update', { id: '5', title: 'Renamed' })).toMatchObject({
      code: 'internal',
      message:
        'the change to 5 was made (snapshot snap_1), but reading it back failed: the browser could not read bookmarks',
    });
  });

  it('report a change that succeeded without reading the tree again', async () => {
    // A change that saves a snapshot reads the tree again after it.
    for (const [tool, args, reads] of [
      ['bookmarks_create', { parentId: '6', title: 'New', url: 'https://new.test/' }, 1],
      ['bookmarks_update', { id: '7', title: 'Crates' }, 2],
      ['bookmarks_move', { id: '6', parentId: '2', index: 0 }, 2],
    ] as const) {
      const { call } = setup({ readsAllowed: reads });
      expect(await call(tool, args), tool).toMatchObject({ type: 'call_result' });
    }
    const { call } = setup({ readsAllowed: 2 });
    expect(await call('bookmarks_move', { id: '6', parentId: '2', index: 0 })).toMatchObject({
      result: { node: { id: '6', parentId: '2', index: 0, path: '/other/Dev', childCount: 1 } },
    });
  });

  it('change nothing if the snapshot is not saved', async () => {
    const { call, writes } = setup({ saveFails: true });
    for (const [tool, args] of [
      ['bookmarks_update', { id: '5', title: 'x' }],
      ['bookmarks_move', { id: '5', parentId: '2' }],
      ['bookmarks_delete', { id: '5' }],
    ] as const) {
      expect(await call(tool, args), tool).toMatchObject({
        code: 'snapshot_failed',
        message: 'snapshot not saved: disk full; nothing was changed',
      });
    }
    expect(writes.update).not.toHaveBeenCalled();
    expect(writes.move).not.toHaveBeenCalled();
    expect(writes.remove).not.toHaveBeenCalled();
  });

  it('check access again right before changing anything', async () => {
    let checks = 0;
    const { call, writes, saved, requireAccess } = setup({
      access: async () => {
        if (++checks === 2) {
          throw new Error('the unlock window closed');
        }
      },
    });
    expect(await call('bookmarks_delete', { id: '5' })).toMatchObject({
      code: 'internal',
      message: 'the unlock window closed',
    });
    expect(saved).toHaveLength(1);
    expect(writes.remove).not.toHaveBeenCalled();
    expect(requireAccess.mock.calls).toEqual([[['delete']], [['delete'], false]]);
  });
});
