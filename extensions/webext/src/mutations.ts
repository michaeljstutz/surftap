// Tools that change bookmarks. Each checks its target against a fresh read
// of the tree, saves a snapshot on the hub before any update, move, or
// delete (refusing to change anything if that fails), and checks access
// again right before calling the browser. Results come from that read and
// the browser's answer; a change that succeeded but cannot be described says
// it was made.
import { browser } from 'wxt/browser';
import { Bookmarks, type TreeNode } from './bookmarks';
import { InvalidArgs, parse, ToolError } from './errors';
import type { BookmarkNode, MutationResult } from './protocol';
import { validate } from './protocol';
import type { Tool, ToolContext } from './tools';

/** The `browser.bookmarks` calls the mutation tools make. */
export interface BookmarkWrites {
  create: (details: {
    parentId: string;
    title: string;
    url?: string;
    index?: number;
  }) => Promise<TreeNode>;
  update: (id: string, changes: { title?: string; url?: string }) => Promise<TreeNode>;
  move: (id: string, destination: { parentId?: string; index?: number }) => Promise<TreeNode>;
  remove: (id: string) => Promise<void>;
  removeTree: (id: string) => Promise<void>;
  /** A read, so a batch can check a folder just before deleting it. */
  getSubTree: (id: string) => Promise<TreeNode[]>;
  /** A read of one node without its children, so a batch can check where
   * a node is just before changing it. */
  get: (id: string) => Promise<TreeNode[]>;
}

export const browserWrites: BookmarkWrites = {
  create: (details) => browser.bookmarks.create(details),
  update: (id, changes) => browser.bookmarks.update(id, changes),
  move: (id, destination) => browser.bookmarks.move(id, destination),
  remove: (id) => browser.bookmarks.remove(id),
  removeTree: (id) => browser.bookmarks.removeTree(id),
  getSubTree: (id) => browser.bookmarks.getSubTree(id),
  get: (id) => browser.bookmarks.get(id),
};

function checkUrl(url: string): void {
  let protocol: string;
  try {
    protocol = new URL(url).protocol;
  } catch {
    throw new InvalidArgs(`url ${JSON.stringify(url)} is not a valid URL`);
  }
  if (protocol !== 'http:' && protocol !== 'https:') {
    throw new InvalidArgs(`url must be http or https, not ${protocol}`);
  }
}

/** `index` as a final position in `folder`, which holds `taken` of the
 * nodes being placed already. Positions count protected folders, which
 * `childCount` leaves out. */
function checkIndex(
  bookmarks: Bookmarks,
  index: number | null | undefined,
  folder: BookmarkNode,
  taken = 0,
): void {
  const last = bookmarks.positions(folder.id) - taken;
  if (index != null && index > last) {
    throw new InvalidArgs(`index ${index} is past the end of ${folder.path} (last index ${last})`);
  }
}

/** The folder a create would add to, after the checks `bookmarks_create`
 * makes. */
export function checkCreate(
  bookmarks: Bookmarks,
  { parentId, url, index }: { parentId: string; url?: string | null; index?: number | null },
): BookmarkNode {
  if (url != null) {
    checkUrl(url);
  }
  const destination = bookmarks.destination(parentId);
  checkIndex(bookmarks, index, destination);
  return destination;
}

/** The node an update would change, after the checks `bookmarks_update`
 * makes. */
export function checkUpdate(
  bookmarks: Bookmarks,
  { id, title, url }: { id: string; title?: string | null; url?: string | null },
): BookmarkNode {
  if (title == null && url == null) {
    throw new InvalidArgs('give title, url, or both');
  }
  const node = bookmarks.changeable(id);
  if (node.kind === 'separator') {
    throw new InvalidArgs(`${node.path} is a separator, which has no title or URL`);
  }
  if (url != null) {
    if (node.kind !== 'bookmark') {
      throw new InvalidArgs(`${node.path} is a folder, which has no URL`);
    }
    checkUrl(url);
  }
  return node;
}

/** The node a move would change, its destination, and the `index` to give
 * the browser, after the checks `bookmarks_move` makes. */
export function checkMove(
  bookmarks: Bookmarks,
  { id, parentId, index }: { id: string; parentId?: string | null; index?: number | null },
): { node: BookmarkNode; destination: BookmarkNode; browserIndex?: number } {
  if (parentId == null && index == null) {
    throw new InvalidArgs('give parentId, index, or both');
  }
  const node = bookmarks.changeable(id);
  const destination = bookmarks.destination(parentId ?? node.parentId!);
  if (bookmarks.within(destination.id, id)) {
    throw new InvalidArgs(`cannot move ${node.path} into itself or a folder inside it`);
  }
  const within = destination.id === node.parentId;
  checkIndex(bookmarks, index, destination, within ? 1 : 0);
  if (index == null) {
    return { node, destination };
  }
  // Chromium places the node before the child at `index` as it was before
  // the move, so a later position in its own folder is one more.
  const later = within && !bookmarks.firefox && index > node.index;
  return { node, destination, browserIndex: later ? index + 1 : index };
}

/** The node a delete would remove, after the checks `bookmarks_delete`
 * makes. */
export function checkDelete(
  bookmarks: Bookmarks,
  { id, recursive }: { id: string; recursive?: boolean | null },
): BookmarkNode {
  const node = bookmarks.changeable(id);
  if (bookmarks.holdsProtected(id)) {
    throw new ToolError(
      'read_only',
      `${node.path} holds a folder the user protected, so it cannot be deleted`,
    );
  }
  const children = node.childCount ?? 0;
  if (children && !recursive) {
    throw new ToolError(
      'not_empty',
      `childCount ${children}: pass recursive: true to delete ${node.path} and everything in it`,
    );
  }
  return node;
}

/** Fails with `conflict` unless every node in `ids` reads the same in
 * `before` and `now`; a folder that gained or lost a child has a new
 * `childCount`, so that counts as changed. */
export function checkUnchanged(before: Bookmarks, now: Bookmarks, ids: string[]): void {
  for (const id of ids) {
    const was = before.node(id);
    let is: BookmarkNode | undefined;
    try {
      is = now.node(id);
    } catch {
      // Gone since: changed too.
    }
    if (JSON.stringify(is) !== JSON.stringify(was)) {
      // Its old path may run through a folder the user just protected, so
      // name it as it reads now, or by ID once it is gone from view.
      throw new ToolError(
        'conflict',
        `${is ? is.path : `ID ${id}`} changed while the snapshot was saved; nothing was deleted, so read it again and retry`,
      );
    }
  }
}

export async function snapshot(
  bookmarks: Bookmarks,
  { saveSnapshot }: ToolContext,
): Promise<string> {
  try {
    return (await saveSnapshot({ nodes: bookmarks.flat() })).snapshotId;
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    throw new ToolError('snapshot_failed', `${message}; nothing was changed`);
  }
}

export function mutationTools(
  getTree: () => Promise<TreeNode[]>,
  writes: BookmarkWrites,
): [string, Tool][] {
  const read = async () => new Bookmarks(await getTree());
  /** The changed node, placed in `before` or, if it moved somewhere `before`
   * lacks, in a new read. The change has happened either way. */
  const result = async (
    before: Bookmarks,
    returned: TreeNode,
    snapshotId?: string,
  ): Promise<MutationResult> => {
    let node: BookmarkNode;
    try {
      node = before.changed(returned);
    } catch {
      try {
        node = (await read()).changed(returned);
      } catch (error) {
        const reason = error instanceof Error ? error.message : String(error);
        const saved = snapshotId == null ? '' : ` (snapshot ${snapshotId})`;
        throw new ToolError(
          'internal',
          `the change to ${returned.id} was made${saved}, but reading it back failed: ${reason}`,
        );
      }
    }
    return snapshotId == null ? { node } : { node, snapshotId };
  };
  return [
    [
      'bookmarks_create',
      {
        capability: 'write',
        check: (args) => parse(validate.CreateArgs, args),
        run: async (args, context) => {
          const { parentId, title, url, index } = parse(validate.CreateArgs, args);
          const bookmarks = await read();
          checkCreate(bookmarks, { parentId, url, index });
          await context.recheck();
          const created = await writes.create({
            parentId,
            title,
            ...(url != null && { url }),
            ...(index != null && { index }),
          });
          return result(bookmarks, created);
        },
      },
    ],
    [
      'bookmarks_update',
      {
        capability: 'write',
        check: (args) => parse(validate.UpdateArgs, args),
        run: async (args, context) => {
          const { id, title, url } = parse(validate.UpdateArgs, args);
          const bookmarks = await read();
          checkUpdate(bookmarks, { id, title, url });
          const snapshotId = await snapshot(bookmarks, context);
          // The user may have protected it while the snapshot uploaded.
          const now = await read();
          checkUpdate(now, { id, title, url });
          await context.recheck();
          const updated = await writes.update(id, {
            ...(title != null && { title }),
            ...(url != null && { url }),
          });
          return result(now, updated, snapshotId);
        },
      },
    ],
    [
      'bookmarks_move',
      {
        capability: 'write',
        check: (args) => parse(validate.MoveArgs, args),
        run: async (args, context) => {
          const { id, parentId, index } = parse(validate.MoveArgs, args);
          const bookmarks = await read();
          checkMove(bookmarks, { id, parentId, index });
          const snapshotId = await snapshot(bookmarks, context);
          // The user may have protected either folder while the snapshot
          // uploaded.
          const now = await read();
          const { browserIndex } = checkMove(now, { id, parentId, index });
          await context.recheck();
          const moved = await writes.move(id, {
            ...(parentId != null && { parentId }),
            ...(browserIndex != null && { index: browserIndex }),
          });
          return result(now, moved, snapshotId);
        },
      },
    ],
    [
      'bookmarks_delete',
      {
        capability: 'delete',
        check: (args) => parse(validate.DeleteArgs, args),
        run: async (args, context): Promise<MutationResult> => {
          const { id, recursive } = parse(validate.DeleteArgs, args);
          const bookmarks = await read();
          const node = checkDelete(bookmarks, { id, recursive });
          const snapshotId = await snapshot(bookmarks, context);
          // A change made while the snapshot uploaded is not in it, so
          // deleting it could not be undone.
          const now = await read();
          // Protection may have changed too, and a protected folder moved in
          // keeps every `childCount` the same.
          checkDelete(now, { id, recursive });
          checkUnchanged(bookmarks, now, bookmarks.ids(id));
          await context.recheck();
          await (node.childCount ? writes.removeTree(id) : writes.remove(id));
          return { node, snapshotId };
        },
      },
    ],
  ];
}
