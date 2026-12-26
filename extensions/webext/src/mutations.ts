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
}

export const browserWrites: BookmarkWrites = {
  create: (details) => browser.bookmarks.create(details),
  update: (id, changes) => browser.bookmarks.update(id, changes),
  move: (id, destination) => browser.bookmarks.move(id, destination),
  remove: (id) => browser.bookmarks.remove(id),
  removeTree: (id) => browser.bookmarks.removeTree(id),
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
 * nodes being placed already. */
function checkIndex(index: number | null | undefined, folder: BookmarkNode, taken = 0): void {
  const last = (folder.childCount ?? 0) - taken;
  if (index != null && index > last) {
    throw new InvalidArgs(`index ${index} is past the end of ${folder.path} (last index ${last})`);
  }
}

async function snapshot(bookmarks: Bookmarks, { saveSnapshot }: ToolContext): Promise<string> {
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
          if (url != null) {
            checkUrl(url);
          }
          const bookmarks = await read();
          checkIndex(index, bookmarks.destination(parentId));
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
          if (title == null && url == null) {
            throw new InvalidArgs('give title, url, or both');
          }
          const bookmarks = await read();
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
          const snapshotId = await snapshot(bookmarks, context);
          await context.recheck();
          const updated = await writes.update(id, {
            ...(title != null && { title }),
            ...(url != null && { url }),
          });
          return result(bookmarks, updated, snapshotId);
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
          if (parentId == null && index == null) {
            throw new InvalidArgs('give parentId, index, or both');
          }
          const bookmarks = await read();
          const node = bookmarks.changeable(id);
          const destination = bookmarks.destination(parentId ?? node.parentId!);
          if (bookmarks.within(destination.id, id)) {
            throw new InvalidArgs(`cannot move ${node.path} into itself or a folder inside it`);
          }
          const within = destination.id === node.parentId;
          checkIndex(index, destination, within ? 1 : 0);
          // Chromium places the node before the child at `index` as it was
          // before the move, so a later position in its own folder is one more.
          const browserIndex =
            index != null && within && !bookmarks.firefox && index > node.index ? index + 1 : index;
          const snapshotId = await snapshot(bookmarks, context);
          await context.recheck();
          const moved = await writes.move(id, {
            ...(parentId != null && { parentId }),
            ...(browserIndex != null && { index: browserIndex }),
          });
          return result(bookmarks, moved, snapshotId);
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
          const node = bookmarks.changeable(id);
          const children = node.childCount ?? 0;
          if (children && !recursive) {
            throw new ToolError(
              'not_empty',
              `childCount ${children}: pass recursive: true to delete ${node.path} and everything in it`,
            );
          }
          const snapshotId = await snapshot(bookmarks, context);
          // A change made while the snapshot uploaded is not in it, so
          // deleting it could not be undone.
          const subtree = JSON.stringify(bookmarks.subtree(id));
          if (JSON.stringify((await read()).subtree(id)) !== subtree) {
            throw new ToolError(
              'conflict',
              `${node.path} changed while its snapshot was saved; nothing was deleted, so read it again and retry`,
            );
          }
          await context.recheck();
          await (children ? writes.removeTree(id) : writes.remove(id));
          return { node, snapshotId };
        },
      },
    ],
  ];
}
