import { describe, expect, it } from 'vite-plus/test';
import { DEFAULT_POLICY } from './access';
import { applyPolicy, type TreeNode } from './bookmarks';
import { setup } from './testing/fake-bookmarks';
import { getCapabilities } from './tools';

describe('top-level folder overrides', () => {
  it('hide a top-level folder like a protected one', async () => {
    const { call, saved } = setup({ rootOverrides: [{ id: '1', hidden: true }] });
    const tree = await call('bookmarks_get_tree', {});
    expect(JSON.stringify(tree)).not.toMatch(/Rust|Dev|Docs/);
    expect(tree).toMatchObject({ result: { nodes: [{ id: '2' }, { id: '3' }] } });
    for (const [tool, args] of [
      ['bookmarks_get', { ids: ['1'] }],
      ['bookmarks_get', { ids: ['5'] }],
      ['bookmarks_get_children', { path: '/bar' }],
      ['bookmarks_create', { parentId: '1', title: 'x' }],
      ['bookmarks_move', { id: '5', parentId: '2' }],
    ] as const) {
      expect(await call(tool, args), `${tool} ${JSON.stringify(args)}`).toMatchObject({
        code: 'not_found',
      });
    }
    expect(await call('bookmarks_search', { query: 'rust' })).toMatchObject({
      result: { nodes: [] },
    });

    await call('bookmarks_export_snapshot', {});
    const nodes = saved[0]!.nodes;
    expect(nodes.find((n) => n.id === '1')).toMatchObject({
      role: 'bar',
      childCount: 0,
      protected: true,
    });
    expect(nodes.some((n) => ['5', '6', '7'].includes(n.id))).toBe(false);
  });

  it('make a top-level folder read-only, but never a managed one writable', async () => {
    const { call, writes, saved } = setup({
      rootOverrides: [
        { id: '2', readOnly: true },
        { id: '3', role: 'other' },
      ],
    });
    for (const parentId of ['2', '3']) {
      expect(await call('bookmarks_create', { parentId, title: 'x' }), parentId).toMatchObject({
        code: 'read_only',
      });
    }
    expect(writes.create).not.toHaveBeenCalled();
    await call('bookmarks_export_snapshot', {});
    const roots = saved[0]!.nodes.filter((n) => n.parentId === '0');
    expect(roots.map((n) => [n.id, n.readOnly])).toEqual([
      ['1', undefined],
      ['2', true],
      ['3', true],
    ]);
    expect(await call('bookmarks_get_children', { path: '/other.x-3' })).toMatchObject({
      result: { nodes: [{ id: '8' }] },
    });
  });

  it('show in the roots report', async () => {
    const tree: TreeNode[] = [
      {
        id: '0',
        title: '',
        children: [{ id: '4', title: 'Vendor', folderType: 'vendor', children: [] }],
      },
    ];
    const capabilities = await getCapabilities(
      {},
      async () => applyPolicy(tree, { rootOverrides: [{ id: '4', role: 'menu', hidden: true }] }),
      async () => ({ policy: DEFAULT_POLICY }),
    );
    expect(capabilities.roots).toEqual([
      {
        id: '4',
        title: '',
        path: '/menu',
        role: 'menu',
        readOnly: false,
        folderType: 'vendor',
        hidden: true,
      },
    ]);
    expect(capabilities.warnings).toEqual(['root (4) is overridden: role menu, hidden']);
    expect(JSON.stringify(capabilities)).not.toContain('Vendor');
  });

  it('keep their titles out of snapshots and unknown-root warnings', async () => {
    const tree: TreeNode[] = [
      {
        id: '0',
        title: '',
        children: [{ id: '9', title: 'Secret project', children: [] }],
      },
    ];
    const shown = applyPolicy(tree, { rootOverrides: [{ id: '9', hidden: true }] });
    expect(JSON.stringify(shown)).not.toContain('Secret project');
    const capabilities = await getCapabilities(
      {},
      async () => shown,
      async () => ({ policy: DEFAULT_POLICY }),
    );
    expect(JSON.stringify(capabilities)).not.toContain('Secret project');
    expect(capabilities.warnings).toContain('unknown root (9) is read-only');
  });
});
