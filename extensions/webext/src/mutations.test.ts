import { describe, expect, it, vi } from 'vite-plus/test';
import type { TreeNode } from './bookmarks';
import type { ToolCall } from './connection';
import type { BookmarkWrites } from './mutations';
import type { Capability, SnapshotData } from './protocol';
import { bundledTools, createDispatch } from './tools';

const chromiumTree = (): TreeNode => ({
  id: '0',
  title: '',
  children: [
    {
      id: '1',
      title: 'Bar',
      folderType: 'bookmarks-bar',
      children: [
        { id: '5', title: 'Rust', url: 'https://rust-lang.org/' },
        {
          id: '6',
          title: 'Dev',
          children: [{ id: '7', title: 'Docs', url: 'https://docs.rs/' }],
        },
      ],
    },
    { id: '2', title: 'Other', folderType: 'other', children: [] },
    {
      id: '3',
      title: 'Managed',
      folderType: 'managed',
      unmodifiable: 'managed',
      children: [{ id: '8', title: 'Intranet', url: 'https://intranet.example/' }],
    },
  ],
});

const firefoxTree = (): TreeNode => ({
  id: 'root________',
  title: '',
  type: 'folder',
  children: [
    {
      id: 'toolbar_____',
      title: 'Bookmarks Toolbar',
      type: 'folder',
      children: [
        { id: 'f5', title: 'Rust', type: 'bookmark', url: 'https://rust-lang.org/' },
        { id: 'sep', title: '', type: 'separator' },
      ],
    },
    { id: 'unfiled_____', title: 'Other Bookmarks', type: 'folder', children: [] },
  ],
});

/**
 * An in-memory bookmark tree with the calls the mutation tools make. A move's
 * `index` follows the browser: Chromium places the node before the child at
 * `index` as it was before the move, Firefox at its final position.
 */
function fakeBrowser(firefox = false) {
  let nextId = 100;
  const root = firefox ? firefoxTree() : chromiumTree();
  const renumber = (node: TreeNode) =>
    node.children?.forEach((child, index) => {
      Object.assign(child, { parentId: node.id, index });
      renumber(child);
    });
  renumber(root);
  const find = (id: string, node = root): TreeNode | undefined =>
    node.id === id ? node : node.children?.map((c) => find(id, c)).find(Boolean);
  const detach = (id: string) => {
    const node = find(id)!;
    const parent = find(node.parentId!)!;
    parent.children!.splice(parent.children!.indexOf(node), 1);
    return node;
  };
  const answer = (id: string): TreeNode => {
    const { children: _, ...node } = find(id)!;
    return structuredClone(node);
  };
  const insert = (parentId: string, node: TreeNode, index?: number) => {
    const children = find(parentId)!.children!;
    children.splice(index ?? children.length, 0, node);
    renumber(root);
  };
  const writes: BookmarkWrites = {
    create: vi.fn(async ({ parentId, title, url, index }) => {
      const node: TreeNode = { id: String(nextId++), title, ...(url ? { url } : { children: [] }) };
      if (firefox) {
        node.type = url ? 'bookmark' : 'folder';
      }
      insert(parentId, node, index);
      return answer(node.id);
    }),
    update: vi.fn(async (id, changes) => {
      Object.assign(find(id)!, changes);
      return answer(id);
    }),
    move: vi.fn(async (id, { parentId, index }) => {
      const node = find(id)!;
      const from = { parentId: node.parentId!, index: node.index! };
      const to = parentId ?? from.parentId;
      detach(id);
      const later = !firefox && to === from.parentId && index != null && index > from.index;
      insert(to, node, later ? index - 1 : index);
      return answer(id);
    }),
    remove: vi.fn(async (id) => {
      detach(id);
      renumber(root);
    }),
    removeTree: vi.fn(async (id) => {
      detach(id);
      renumber(root);
    }),
  };
  const getTree = async () => [structuredClone(root)];
  return { writes, getTree, insert };
}

function setup({
  firefox = false,
  saveFails = false,
  /** Reads of the tree after this many fail. */
  readsAllowed = Infinity,
  onSave = (_browser: ReturnType<typeof fakeBrowser>) => {},
  access = async (_capability: Capability, _approved?: boolean) => {},
} = {}) {
  const browser = fakeBrowser(firefox);
  const { writes, getTree } = browser;
  let reads = 0;
  const countedTree = async () => {
    if (++reads > readsAllowed) {
      throw new Error('the browser could not read bookmarks');
    }
    return getTree();
  };
  const saved: SnapshotData[] = [];
  const saveSnapshot = async (data: SnapshotData) => {
    if (saveFails) {
      throw new Error('snapshot not saved: disk full');
    }
    saved.push(data);
    onSave(browser);
    return { snapshotId: `snap_${saved.length}`, folderCount: 0, bookmarkCount: 0 };
  };
  const requireAccess = vi.fn(access);
  const dispatch = createDispatch(bundledTools(countedTree, writes), { requireAccess });
  const call = (tool: string, args: unknown) =>
    dispatch(
      { type: 'call', callId: 7, tool, caller: 'agent', callerId: 'tok_agent', args } as ToolCall,
      () => {},
      saveSnapshot,
    );
  /** Titles of the children of `id`, in order. */
  const titles = async (id: string) => {
    const find = (node: TreeNode): TreeNode | undefined =>
      node.id === id ? node : node.children?.map(find).find(Boolean);
    return find((await getTree())[0]!)!.children!.map((child) => child.title);
  };
  return { call, writes, saved, requireAccess, getTree, titles };
}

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
        '/bar/Dev changed while its snapshot was saved; nothing was deleted, so read it again and retry',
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

    const unreadable = setup({ onSave: reparent, readsAllowed: 1 });
    expect(await unreadable.call('bookmarks_update', { id: '5', title: 'Renamed' })).toMatchObject({
      code: 'internal',
      message:
        'the change to 5 was made (snapshot snap_1), but reading it back failed: the browser could not read bookmarks',
    });
  });

  it('report a change that succeeded without reading the tree again', async () => {
    for (const [tool, args] of [
      ['bookmarks_create', { parentId: '6', title: 'New', url: 'https://new.test/' }],
      ['bookmarks_update', { id: '7', title: 'Crates' }],
      ['bookmarks_move', { id: '6', parentId: '2', index: 0 }],
    ] as const) {
      const { call } = setup({ readsAllowed: 1 });
      expect(await call(tool, args), tool).toMatchObject({ type: 'call_result' });
    }
    const { call } = setup({ readsAllowed: 1 });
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
    expect(requireAccess.mock.calls).toEqual([['delete'], ['delete', false]]);
  });
});
