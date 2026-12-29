// An in-memory browser bookmark tree and dispatcher for the mutation and
// batch tool tests.
import { vi } from 'vite-plus/test';
import { AccessDenied } from '../access';
import { applyPolicy, type TreeNode } from '../bookmarks';
import type { ToolCall } from '../connection';
import type { BookmarkWrites } from '../mutations';
import type { Prompts } from '../prompts';
import type { BackupData, Capability, FolderLimits, RootOverride } from '../protocol';
import { bundledTools, createDispatch } from '../tools';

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
export function fakeBrowser(firefox = false) {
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
    getSubTree: vi.fn(async (id) => [structuredClone(find(id)!)]),
    get: vi.fn(async (id) => {
      const { children: _, ...node } = structuredClone(find(id)!);
      return [node];
    }),
  };
  const getTree = async () => [structuredClone(root)];
  return { writes, getTree, insert };
}

export function setup({
  firefox = false,
  saveFails = false,
  /** Reads of the tree after this many fail. */
  readsAllowed = Infinity,
  onSave = (_browser: ReturnType<typeof fakeBrowser>) => {},
  access = async (_capability: Capability, _approved?: boolean) => {},
  prompts = undefined as Prompts | undefined,
  /** Folders the user protected; read on every call, so tests can change it. */
  protectedIds = [] as string[],
  /** Likewise, the user's top-level folder overrides. */
  rootOverrides = [] as RootOverride[],
  /** Likewise, the user's folder limits. */
  folderLimits = undefined as FolderLimits | undefined,
} = {}) {
  const browser = fakeBrowser(firefox);
  const { writes, getTree } = browser;
  let reads = 0;
  const countedTree = async () => {
    if (++reads > readsAllowed) {
      throw new Error('the browser could not read bookmarks');
    }
    return applyPolicy(await getTree(), await policy());
  };
  const saved: BackupData[] = [];
  const saveBackup = async (data: BackupData) => {
    if (saveFails) {
      throw new Error('backup not saved: disk full');
    }
    saved.push(data);
    onSave(browser);
    return { backupId: `bak_${saved.length}`, folderCount: 0, bookmarkCount: 0 };
  };
  // Checks each capability with `access`, stopping at the first refusal.
  const requireAccess = vi.fn(
    async (capabilities: readonly Capability[], approved?: boolean, outside?: string) => {
      if (outside !== undefined) {
        throw new AccessDenied('not_offered', outside);
      }
      for (const capability of capabilities) {
        await access(capability, approved);
      }
    },
  );
  const policy = async () => ({
    protectedFolders: protectedIds,
    rootOverrides,
    ...(folderLimits && { folderLimits }),
  });
  const dispatch = createDispatch(bundledTools(countedTree, writes, policy), {
    requireAccess,
    ...(prompts && { prompts }),
  });
  /** Request IDs of calls held for approval. */
  const pending: string[] = [];
  const call = (tool: string, args: unknown) =>
    dispatch(
      { type: 'call', callId: 7, tool, caller: 'agent', callerId: 'tok_agent', args } as ToolCall,
      ({ requestId }) => pending.push(requestId),
      saveBackup,
    );
  /** Titles of the children of `id`, in order. */
  const titles = async (id: string) => {
    const find = (node: TreeNode): TreeNode | undefined =>
      node.id === id ? node : node.children?.map(find).find(Boolean);
    return find((await getTree())[0]!)!.children!.map((child) => child.title);
  };
  return { call, writes, saved, requireAccess, getTree, titles, pending, saveBackup };
}
