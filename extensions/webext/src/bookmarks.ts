// One reading of the browser's bookmark tree, for the read tools and for
// checking mutations before they run. Paths come from the roots report, so
// agents never see browser-specific root IDs.
import { AccessDenied } from './access';
import { InvalidArgs, ToolError } from './errors';
import { LIMITED, limitRefusal, type Reach } from './limits';
import type {
  BookmarkKind,
  BookmarkNode,
  BookmarkRoot,
  DuplicateGroup,
  FolderLimits,
  GetArgs,
  GetChildrenArgs,
  GetTreeArgs,
  NodesResult,
  PolicyConfig,
  SearchArgs,
  SearchResult,
} from './protocol';
import { describeRoots, type RootNode } from './roots';

/** The fields of a browser bookmark node the read tools use. */
/** What a delete would remove, to compare with the browser right before. */
export interface NodeContent {
  id: string;
  title: string;
  url?: string;
  /** Absent for the node the delete names. */
  parentId?: string;
}

export interface TreeNode extends RootNode {
  parentId?: string;
  index?: number;
  url?: string;
  dateAdded?: number;
  /** Firefox only. */
  type?: string;
  children?: TreeNode[];
  /** Set by `protect` on a folder the user protected, and by `applyPolicy`
   * on a top-level folder the user hid. */
  protected?: true;
  /** Set by `applyPolicy` on the browser's top-level node. */
  folderLimits?: FolderLimits;
}

/**
 * The tree with each folder in `ids` below the top-level ones replaced by a
 * stand-in: same ID and position, no title, nothing inside.
 */
export function protect(tree: TreeNode[], ids: readonly string[]): TreeNode[] {
  if (!ids.length) {
    return tree;
  }
  const hidden = new Set(ids);
  const walk = (node: TreeNode): TreeNode =>
    hidden.has(node.id) && kindOf(node) === 'folder'
      ? {
          id: node.id,
          ...(node.parentId !== undefined && { parentId: node.parentId }),
          ...(node.index !== undefined && { index: node.index }),
          ...(node.type !== undefined && { type: node.type }),
          title: '',
          children: [],
          protected: true,
        }
      : { ...node, ...(node.children && { children: node.children.map(walk) }) };
  return tree.map((top) => ({
    ...top,
    ...(top.children && {
      children: top.children.map((root) => ({
        ...root,
        ...(root.children && { children: root.children.map(walk) }),
      })),
    }),
  }));
}

/**
 * The tree as the user's policy shows it to agents: protected folders
 * reduced to stand-ins, and each top-level folder carrying the user's
 * override, a hidden one emptied, untitled and marked `protected` like them.
 * The top-level node carries the user's folder limits.
 */
export function applyPolicy(
  tree: TreeNode[],
  { protectedFolders = [], rootOverrides = [], folderLimits }: Partial<PolicyConfig>,
): TreeNode[] {
  const protectedTree = protect(tree, protectedFolders).map((top) =>
    folderLimits ? { ...top, folderLimits } : top,
  );
  if (!rootOverrides.length) {
    return protectedTree;
  }
  const overrides = new Map(rootOverrides.map((each) => [each.id, each]));
  return protectedTree.map((top) => ({
    ...top,
    ...(top.children && {
      children: top.children.map((root) => {
        const override = overrides.get(root.id);
        if (!override) {
          return root;
        }
        return override.hidden
          ? { ...root, override, title: '', children: [], protected: true as const }
          : { ...root, override };
      }),
    }),
  }));
}

const DEFAULT_SEARCH_LIMIT = 100;
/** Folder levels one read expands, within the hub's JSON nesting limit. */
export const MAX_DEPTH = 40;

interface Entry {
  node: TreeNode;
  path: string;
  kind: BookmarkKind;
  /** Set on root entries only. */
  root?: BookmarkRoot;
  /** The root this entry is in, or is. */
  top: BookmarkRoot;
}

interface Shape {
  depth: number;
  includeBookmarks: boolean;
  /** Fail rather than stop at `depth` with folders left unexpanded. */
  complete?: boolean;
}

/**
 * `/` in a title shows as `\/`, `\` as `\\`, an empty title as `""`, and a
 * title that is exactly `""` as `\"\"`.
 */
export function escapeTitle(title: string): string {
  if (title === '') {
    return '""';
  }
  if (title === '""') {
    return '\\"\\"';
  }
  return title.replace(/\\/g, '\\\\').replace(/\//g, '\\/');
}

/** Splits an absolute path into unescaped segments. */
export function parsePath(path: string): string[] {
  if (!path.startsWith('/')) {
    throw new InvalidArgs(`path ${JSON.stringify(path)} must start with /`);
  }
  const segments: string[] = [];
  let current = '';
  // The segment as written; only an unescaped `""` means an empty title.
  let raw = '';
  const finish = () => {
    if (raw === '') {
      throw new InvalidArgs(
        `path ${JSON.stringify(path)} has an empty segment; write "" for an empty title`,
      );
    }
    segments.push(raw === '""' ? '' : current);
    current = '';
    raw = '';
  };
  for (let i = 1; i < path.length; i++) {
    const c = path[i]!;
    if (c === '\\') {
      const next = path[++i];
      if (next !== '\\' && next !== '/' && next !== '"') {
        throw new InvalidArgs(`path ${JSON.stringify(path)}: use \\\\ for a backslash`);
      }
      current += next;
      raw += c + next;
    } else if (c === '/') {
      finish();
    } else {
      current += c;
      raw += c;
    }
  }
  finish();
  return segments;
}

export function kindOf(node: TreeNode): BookmarkKind {
  if (node.type === 'separator' || node.type === 'bookmark' || node.type === 'folder') {
    return node.type;
  }
  return node.url === undefined ? 'folder' : 'bookmark';
}

function candidates(entries: Entry[]): string {
  return entries.map((entry) => `${entry.path} (id ${entry.node.id})`).join(', ');
}

export class Bookmarks {
  readonly roots: BookmarkRoot[];
  /**
   * Firefox gives every node a `type` and reads a move's `index` as the final
   * position; Chromium reads it as a position before the node is taken out.
   */
  readonly firefox: boolean;
  private readonly limits: FolderLimits;
  private readonly entries = new Map<string, Entry>();
  /** Every entry below the browser's top-level node, in tree order. */
  private readonly ordered: Entry[] = [];

  constructor(tree: TreeNode[]) {
    this.roots = describeRoots(tree).roots;
    this.firefox = tree[0]?.type !== undefined;
    this.limits = tree[0]?.folderLimits ?? {};
    const rootsById = new Map(this.roots.map((root) => [root.id, root]));
    const walk = (node: TreeNode, path: string, top: BookmarkRoot, root?: BookmarkRoot) => {
      const entry: Entry = { node, path, kind: kindOf(node), root, top };
      this.entries.set(node.id, entry);
      this.ordered.push(entry);
      for (const child of node.children ?? []) {
        walk(child, `${path}/${escapeTitle(child.title)}`, top);
      }
    };
    for (const node of tree[0]?.children ?? []) {
      const root = rootsById.get(node.id)!;
      walk(node, root.path, root, root);
    }
  }

  getTree(args: GetTreeArgs): NodesResult {
    if (args.folderId != null && args.path != null) {
      throw new InvalidArgs('give at most one of folderId and path');
    }
    const shape = {
      depth: args.maxDepth ?? MAX_DEPTH,
      includeBookmarks: args.includeBookmarks ?? true,
      complete: args.maxDepth == null,
    };
    const start =
      args.folderId != null || args.path != null
        ? [this.folder(args.folderId, args.path)]
        : this.ordered.filter((entry) => entry.root && !entry.node.protected);
    return { nodes: start.map((entry) => this.toNode(entry, shape)) };
  }

  /** Every node in tree order, each without `children`, for a backup;
   * a protected folder is its stand-in, marked `protected`. */
  flat(): BookmarkNode[] {
    return this.ordered.map((entry) => {
      const node = this.toNode(entry, SHALLOW);
      return entry.node.protected ? { ...node, protected: true } : node;
    });
  }

  getChildren(args: GetChildrenArgs): NodesResult {
    if ((args.folderId == null) === (args.path == null)) {
      throw new InvalidArgs('give exactly one of folderId and path');
    }
    const folder = this.folder(args.folderId, args.path);
    return { nodes: this.children(folder).map((entry) => this.toNode(entry, SHALLOW)) };
  }

  get(args: GetArgs): NodesResult {
    const missing = args.ids.filter((id) => {
      const entry = this.entries.get(id);
      return !entry || entry.node.protected;
    });
    if (missing.length) {
      throw new ToolError('not_found', `no bookmark or folder has ID ${missing.join(', ')}`);
    }
    return { nodes: args.ids.map((id) => this.toNode(this.entries.get(id)!, SHALLOW)) };
  }

  search(args: SearchArgs): SearchResult {
    const limit = args.limit ?? DEFAULT_SEARCH_LIMIT;
    let scope = this.ordered.filter((entry) => !entry.node.protected);
    if (args.pathPrefix != null) {
      scope = this.descendants(this.resolve(args.pathPrefix));
    }
    const words = args.query?.toLowerCase().split(/\s+/).filter(Boolean) ?? [];
    const domain = args.domain?.toLowerCase();
    const matches = scope.filter((entry) => {
      const { node } = entry;
      if (args.kind != null && entry.kind !== args.kind) {
        return false;
      }
      if (args.url != null && node.url !== args.url) {
        return false;
      }
      if (domain !== undefined && !hostMatches(node.url, domain)) {
        return false;
      }
      const text = `${node.title} ${node.url ?? ''}`.toLowerCase();
      return words.every((word) => text.includes(word));
    });

    if (args.findDuplicates) {
      const byUrl = Map.groupBy(
        matches.filter((entry) => entry.kind === 'bookmark' && entry.node.url !== undefined),
        (entry) => entry.node.url!,
      );
      const groups: DuplicateGroup[] = [...byUrl]
        .filter(([, entries]) => entries.length > 1)
        .map(([url, entries]) => ({ url, nodes: entries.map((e) => this.toNode(e, SHALLOW)) }));
      return { nodes: [], duplicates: groups.slice(0, limit), truncated: groups.length > limit };
    }
    return {
      nodes: matches.slice(0, limit).map((entry) => this.toNode(entry, SHALLOW)),
      duplicates: [],
      truncated: matches.length > limit,
    };
  }

  /** Throws unless the user's folder limits allow a change to `id`, into
   * `parentId`, or both. An ID agents cannot see is refused the same way as
   * one outside, so the answer does not tell them apart. */
  requireInLimits(op: Reach['op'], { id, parentId }: { id?: string; parentId?: string | null }) {
    const refusal = limitRefusal(this.limits, {
      op,
      ...(id !== undefined && { from: this.chain(id).slice(1) }),
      ...(parentId != null && { into: this.chain(parentId) }),
    });
    if (refusal !== undefined) {
      throw new AccessDenied('not_offered', refusal);
    }
  }

  /** The folder limits as agents may see them: without folders that are gone,
   * protected, hidden, or read-only, which allow nothing. */
  visibleLimits(): FolderLimits {
    const usable = (id: string) => {
      const entry = this.entries.get(id);
      return entry?.kind === 'folder' && !entry.node.protected && !entry.top.readOnly;
    };
    const visible: FolderLimits = {};
    for (const capability of LIMITED) {
      const folders = this.limits[capability];
      if (folders != null) {
        visible[capability] = folders.filter(usable);
      }
    }
    return visible;
  }

  /** The node a mutation would change; roots and read-only nodes refuse. */
  changeable(id: string): BookmarkNode {
    const entry = this.entry(id);
    if (entry.root) {
      throw new ToolError('read_only', `${entry.path} is a root and cannot be changed`);
    }
    this.requireWritable(entry);
    return this.toNode(entry, SHALLOW);
  }

  /** The folder a mutation would add a child to. */
  destination(folderId: string): BookmarkNode {
    const entry = this.folder(folderId, null);
    this.requireWritable(entry);
    return this.toNode(entry, SHALLOW);
  }

  /** Whether agents can see a node with this ID. */
  has(id: string): boolean {
    return this.chain(id).length > 0;
  }

  /** The node with this ID. */
  node(id: string): BookmarkNode {
    return this.toNode(this.entry(id), SHALLOW);
  }

  /** How many positions folder `id` has, protected folders included. */
  positions(id: string): number {
    return this.entry(id).node.children?.length ?? 0;
  }

  /** IDs of `id` and everything inside it, in tree order. */
  ids(id: string): string[] {
    const entry = this.entry(id);
    return [entry, ...this.descendants(entry)].map((each) => each.node.id);
  }

  /** The node at `id` and everything inside it, protected folders left
   * out: each one's ID, title, URL, and parent, the node's own included. */
  contents(id: string): NodeContent[] {
    const walk = (entry: Entry, parentId?: string): NodeContent[] => [
      {
        id: entry.node.id,
        title: entry.node.title,
        ...(entry.node.url !== undefined && { url: entry.node.url }),
        ...(parentId !== undefined && { parentId }),
      },
      ...this.children(entry).flatMap((child) => walk(child, entry.node.id)),
    ];
    const entry = this.entry(id);
    return walk(entry, entry.node.parentId);
  }

  // Planning a batch applies each change to this reading in place, after the
  // checks the tools make, touching only the folders and subtree involved.
  // `flat` does not follow these changes.

  plannedCreate(parentId: string, node: TreeNode, index?: number | null): void {
    const parent = this.entry(parentId);
    const children = (parent.node.children ??= []);
    children.splice(index ?? children.length, 0, node);
    this.reindex(parent);
    this.place(node, parent);
  }

  plannedUpdate(id: string, changes: { title?: string; url?: string }): void {
    const entry = this.entry(id);
    Object.assign(entry.node, changes);
    this.place(entry.node, this.entry(entry.node.parentId!));
  }

  plannedMove(id: string, parentId: string, index?: number | null): void {
    const { node } = this.entry(id);
    const from = this.entry(node.parentId!);
    from.node.children!.splice(node.index!, 1);
    this.reindex(from);
    const to = this.entry(parentId);
    const children = (to.node.children ??= []);
    children.splice(index ?? children.length, 0, node);
    this.reindex(to);
    this.place(node, to);
  }

  plannedRemove(id: string): void {
    const ids = this.ids(id);
    const { node } = this.entry(id);
    const parent = this.entry(node.parentId!);
    parent.node.children!.splice(node.index!, 1);
    this.reindex(parent);
    for (const each of ids) {
      this.entries.delete(each);
    }
  }

  private reindex(parent: Entry): void {
    parent.node.children!.forEach((child, index) => {
      child.parentId = parent.node.id;
      child.index = index;
    });
  }

  /** Records `node` and everything in it under `parent`, with fresh paths. */
  private place(node: TreeNode, parent: Entry): void {
    const entry: Entry = {
      node,
      path: `${parent.path}/${escapeTitle(node.title)}`,
      kind: kindOf(node),
      top: parent.top,
    };
    this.entries.set(node.id, entry);
    for (const child of node.children ?? []) {
      this.place(child, entry);
    }
  }

  /**
   * A node as the browser returned it from a create, update, or move, placed
   * in this reading of the tree, which was taken before the change.
   */
  changed(returned: TreeNode): BookmarkNode {
    const parent = this.entry(returned.parentId!);
    const existing = this.entries.get(returned.id);
    const node = { ...returned, children: existing?.node.children ?? [] };
    return this.toNode(
      {
        node,
        path: `${parent.path}/${escapeTitle(returned.title)}`,
        kind: existing?.kind ?? kindOf(node),
        top: parent.top,
      },
      SHALLOW,
    );
  }

  /** Whether a protected folder is inside `id`, which deleting it would
   * remove too. */
  holdsProtected(id: string): boolean {
    const holds = (node: TreeNode): boolean =>
      (node.children ?? []).some((child) => child.protected || holds(child));
    return holds(this.entry(id).node);
  }

  /** Whether `id` is `ancestorId` or inside it. */
  within(id: string, ancestorId: string): boolean {
    return this.chain(id).includes(ancestorId);
  }

  /** `id` and the folders it is in, innermost first; empty for an ID agents
   * cannot see. */
  private chain(id: string): string[] {
    const ids: string[] = [];
    let entry = this.entries.get(id);
    if (entry?.node.protected) {
      return ids;
    }
    while (entry) {
      ids.push(entry.node.id);
      entry = entry.node.parentId == null ? undefined : this.entries.get(entry.node.parentId);
    }
    return ids;
  }

  private entry(id: string): Entry {
    const entry = this.entries.get(id);
    if (!entry || entry.node.protected) {
      throw new ToolError('not_found', `no bookmark or folder has ID ${id}`);
    }
    return entry;
  }

  private requireWritable(entry: Entry): void {
    if (entry.top.readOnly) {
      throw new ToolError(
        'read_only',
        `${entry.path} is in ${entry.top.path}, which this browser does not let extensions change`,
      );
    }
  }

  private folder(folderId: string | null | undefined, path: string | null | undefined): Entry {
    if (path != null) {
      return this.resolve(path);
    }
    const entry = this.entries.get(folderId!);
    if (!entry || entry.node.protected) {
      throw new ToolError('not_found', `no folder has ID ${folderId}`);
    }
    if (entry.kind !== 'folder') {
      throw new InvalidArgs(`${entry.path} (id ${folderId}) is not a folder`);
    }
    return entry;
  }

  /** The folder at an exact path. */
  private resolve(path: string): Entry {
    const [rootName, ...rest] = parsePath(path);
    const rootPath = `/${escapeTitle(rootName!)}`;
    const roots = this.ordered.filter((entry) => entry.root && !entry.node.protected);
    const root = roots.find((entry) => entry.path === rootPath);
    if (!root) {
      const qualified = roots.filter((entry) => entry.path.startsWith(`${rootPath}.`));
      if (qualified.length) {
        throw new ToolError(
          'ambiguous_path',
          `${rootPath} has several roots; use one of ${candidates(qualified)}`,
        );
      }
      throw new ToolError(
        'not_found',
        `no root ${rootPath}; roots are ${roots.map((entry) => entry.path).join(', ')}`,
      );
    }
    let current = root;
    for (const title of rest) {
      const found = this.children(current).filter(
        (entry) => entry.kind === 'folder' && entry.node.title === title,
      );
      if (found.length > 1) {
        throw new ToolError(
          'ambiguous_path',
          `several folders match ${found[0]!.path}; use folderId ${found.map((e) => e.node.id).join(' or ')}`,
        );
      }
      if (!found.length) {
        throw new ToolError('not_found', `no folder ${JSON.stringify(title)} in ${current.path}`);
      }
      current = found[0]!;
    }
    return current;
  }

  private descendants(entry: Entry): Entry[] {
    return this.children(entry).flatMap((child) => [child, ...this.descendants(child)]);
  }

  /** The entries in a folder, protected ones left out. */
  private children(entry: Entry): Entry[] {
    return (entry.node.children ?? [])
      .map((child) => this.entries.get(child.id)!)
      .filter((child) => !child.node.protected);
  }

  private toNode(entry: Entry, shape: Shape): BookmarkNode {
    const { node, kind, root } = entry;
    const result: BookmarkNode = {
      id: node.id,
      parentId: node.parentId ?? null,
      index: node.index ?? 0,
      kind,
      title: node.title,
      path: entry.path,
    };
    if (kind === 'bookmark' && node.url !== undefined) {
      result.url = node.url;
    }
    if (root?.role) {
      result.role = root.role;
    }
    if (root?.storage) {
      result.storage = root.storage;
    }
    if (root?.readOnly) {
      result.readOnly = true;
    }
    if (node.dateAdded !== undefined) {
      result.dateAdded = new Date(node.dateAdded).toISOString();
    }
    if (kind === 'folder') {
      const children = this.children(entry);
      result.childCount = children.length;
      const shown = children.filter((child) => shape.includeBookmarks || child.kind === 'folder');
      if (shape.depth === 0 && shape.complete && shown.length) {
        throw new InvalidArgs(
          `folders nest more than ${MAX_DEPTH} levels deep; pass maxDepth and read deeper folders by folderId`,
        );
      }
      if (shape.depth > 0) {
        const next = { ...shape, depth: shape.depth - 1 };
        result.children = shown.map((child) => this.toNode(child, next));
      }
    }
    return result;
  }
}

const SHALLOW: Shape = { depth: 0, includeBookmarks: true };

function hostMatches(url: string | undefined, domain: string): boolean {
  if (url === undefined) {
    return false;
  }
  try {
    const host = new URL(url).hostname.toLowerCase();
    return host === domain || host.endsWith(`.${domain}`);
  } catch {
    return false;
  }
}
