// `bookmarks_batch`: plans every operation against a copy of the tree with
// the same checks as the single tools, so a batch that cannot run as a whole
// changes nothing. A large batch needs the user to confirm its size. Then it
// saves one backup (unless it only creates),
// checks access before each step, and applies the steps in order, mapping
// each create's `ref` to the ID the browser gives it.
import { AccessDenied } from './access';
import { Bookmarks, type NodeContent, type TreeNode } from './bookmarks';
import { InvalidArgs, parse, ToolError } from './errors';
import { limitRefusal } from './limits';
import {
  checkCreate,
  checkDelete,
  checkMove,
  checkUnchanged,
  checkUpdate,
  backup,
  limitedBy,
  type BookmarkWrites,
} from './mutations';
import type {
  BatchArgs,
  BatchOp,
  BatchOutcome,
  BatchResult,
  BookmarkNode,
  Capability,
  PolicyConfig,
} from './protocol';
import { validate } from './protocol';
import type { LargeChange } from './prompts';
import type { Tool } from './tools';

export const MAX_BATCH = 5000;
/** Past either, the user must confirm the batch, even in an unlock window. */
export const CONFIRM_OPERATIONS = 200;
export const CONFIRM_REMOVED = 50;
/** UTF-8 bytes of planned nodes a result may carry: the hub takes at most
 * 16 MiB of result text, and the rest of each outcome needs room too. */
export const MAX_RESULT_NODE_BYTES = 12 << 20;

/** One operation as planned: what to ask the browser, and the node it leaves. */
interface Step {
  op: BatchOp;
  /** The node after the step, or before a delete, with planned IDs. */
  node: BookmarkNode;
  /** For a create: the planned ID later steps use. */
  planned?: string;
  browserIndex?: number;
  /** For a delete: the planned IDs of everything inside the node then. */
  inside?: string[];
  /** For a delete: the node and everything inside it as planned, with
   * planned IDs, to check nothing changed right before deleting. */
  contents?: NodeContent[];
}

function checkSize(args: unknown): void {
  const operations = (args as { operations?: unknown } | null)?.operations;
  if (Array.isArray(operations) && operations.length > MAX_BATCH) {
    throw new ToolError(
      'batch_too_large',
      `${operations.length} operations; a batch holds at most ${MAX_BATCH}`,
    );
  }
}

/** Every capability the batch uses: the browser settings are independent,
 * so a batch that deletes and writes needs both. */
function capabilities(args: unknown): Capability[] {
  const { operations, dryRun } = parse(validate.BatchArgs, args);
  if (dryRun) {
    return ['read'];
  }
  const needs: Capability[] = [];
  if (operations.some((op) => op.op !== 'delete')) {
    needs.push('write');
  }
  if (operations.some((op) => op.op === 'delete')) {
    needs.push('delete');
  }
  return needs;
}

/** The batch's size, if large enough that the user must confirm it. */
function largeChange(operations: BatchOp[], steps: Step[]): LargeChange | undefined {
  const removed = steps.reduce((n, step) => n + (step.inside ? step.inside.length + 1 : 0), 0);
  if (operations.length <= CONFIRM_OPERATIONS && removed <= CONFIRM_REMOVED) {
    return undefined;
  }
  const count = (kind: BatchOp['op']) => operations.filter((op) => op.op === kind).length;
  return {
    operations: operations.length,
    create: count('create'),
    update: count('update'),
    move: count('move'),
    delete: count('delete'),
    removed,
  };
}

function utf8Bytes(value: unknown): number {
  return new TextEncoder().encode(JSON.stringify(value)).length;
}

/** Leaves out nodes from the first that passes the budget on, for when
 * steps failed and the result no longer matches the plan checked earlier. */
function fit(results: BatchOutcome[]): void {
  let bytes = 0;
  for (const result of results) {
    if (result.node) {
      bytes += utf8Bytes(result.node);
      if (bytes > MAX_RESULT_NODE_BYTES) {
        delete result.node;
      }
    }
  }
}

function message(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function failure(error: unknown) {
  return {
    code: error instanceof ToolError ? error.code : ('internal' as const),
    message: message(error),
  };
}

/** Plans `operations` against a copy of `tree`, throwing for the first one
 * that could not run, or once the planned nodes pass what a result may hold,
 * before building the rest. */
function plan(tree: TreeNode[], operations: BatchOp[]): Step[] {
  const planOne = planner(tree);
  let bytes = 0;
  const counted = (step: Step): Step => {
    // Each node's JSON plus its separating comma in the result.
    bytes += utf8Bytes(step.node) + 1;
    if (bytes > MAX_RESULT_NODE_BYTES) {
      throw new ToolError(
        'batch_too_large',
        `the result would hold more than ${MAX_RESULT_NODE_BYTES / 2 ** 20} MiB of bookmarks, more than the hub accepts; split the batch`,
      );
    }
    return step;
  };

  return operations.map((op, i): Step => {
    try {
      return counted(planOne(op, i));
    } catch (error) {
      const code = error instanceof ToolError ? error.code : 'internal';
      throw new ToolError(code, named(op, i, error));
    }
  });
}

function named(op: BatchOp, i: number, error: unknown): string {
  return `operations[${i}] (${op.op}): ${message(error)}`;
}

/** Throws `AccessDenied` for the first operation the folder limits refuse.
 * One that fails for another reason is passed over: this runs before the gate,
 * so its answer must not show the agent whether that operation would work. */
function checkLimits(tree: TreeNode[], operations: BatchOp[]): void {
  const planOne = planner(tree);
  for (const [i, op] of operations.entries()) {
    try {
      planOne(op, i);
    } catch (error) {
      if (error instanceof AccessDenied) {
        throw new AccessDenied('not_offered', named(op, i, error));
      }
    }
  }
}

/** Plans one operation at a time against a copy of `tree`, each as the ones
 * before it leave the tree. */
function planner(tree: TreeNode[]): (op: BatchOp, i: number) => Step {
  const bookmarks = new Bookmarks(structuredClone(tree));
  const refs = new Set<string>();
  const known = (id: string) => {
    if (id.startsWith('$') && !refs.has(id)) {
      throw new InvalidArgs(`${id} is not the ref of an earlier create`);
    }
    return id;
  };

  return (op, i) => {
    switch (op.op) {
      case 'create': {
        checkCreate(bookmarks, { ...op, parentId: known(op.parentId) });
        if (op.ref != null && refs.has(op.ref)) {
          throw new InvalidArgs(`ref ${op.ref} is used twice`);
        }
        // Not a browser ID or a valid ref, so it cannot clash with either.
        const planned = op.ref ?? `$#${i}`;
        if (op.ref != null) {
          refs.add(op.ref);
        }
        const node: TreeNode = {
          id: planned,
          title: op.title,
          ...(op.url != null ? { url: op.url } : { children: [] }),
        };
        bookmarks.plannedCreate(op.parentId, node, op.index);
        return { op, planned, node: bookmarks.node(planned) };
      }
      case 'update': {
        checkUpdate(bookmarks, { ...op, id: known(op.id) });
        bookmarks.plannedUpdate(op.id, {
          ...(op.title != null && { title: op.title }),
          ...(op.url != null && { url: op.url }),
        });
        return { op, node: bookmarks.node(op.id) };
      }
      case 'move': {
        const { destination, browserIndex } = checkMove(bookmarks, {
          ...op,
          id: known(op.id),
          ...(op.parentId != null && { parentId: known(op.parentId) }),
        });
        bookmarks.plannedMove(op.id, destination.id, op.index);
        return { op, browserIndex, node: bookmarks.node(op.id) };
      }
      case 'delete': {
        const node = checkDelete(bookmarks, { ...op, id: known(op.id) });
        const contents = bookmarks.contents(op.id);
        const inside = contents.slice(1).map((each) => each.id);
        bookmarks.plannedRemove(op.id);
        return { op, node, inside, contents };
      }
    }
  };
}

/** Throws unless every existing node the step changes, or puts something
 * in, is still outside the folders the user protects or hides now and inside
 * the ones they limit the change to: sync may have moved it, or a folder
 * holding it, since the plan, and the user may have changed either setting. */
async function checkFolders(
  step: Step,
  prepared: Prepared,
  real: (id: string) => string,
  ids: ReadonlyMap<string, string>,
  { protectedFolders = [], rootOverrides = [], folderLimits }: Partial<PolicyConfig>,
  writes: BookmarkWrites,
): Promise<void> {
  const protectedIds = new Set([
    ...protectedFolders,
    ...rootOverrides.filter((each) => each.hidden).map((each) => each.id),
  ]);
  if (!protectedIds.size && !folderLimits) {
    return;
  }
  const { op } = step;
  // A delete takes everything inside too, which `prepare` checked is what
  // the plan expects; none of it may have been protected since.
  if (op.op === 'delete') {
    const inside = step.inside!.map((each) => (each.startsWith('$') ? ids.get(each) : each));
    if (inside.some((each) => each !== undefined && protectedIds.has(each))) {
      throw new ToolError(
        'conflict',
        `${step.node.path} now holds a protected folder, so the batch did not delete it`,
      );
    }
  }
  const touched = [prepared.id];
  if (op.op === 'move' && op.parentId != null) {
    touched.push(real(op.parentId));
  }
  const chains: string[][] = [];
  for (const id of touched) {
    const seen = new Set<string>();
    for (let at: string | undefined = id; at != null && !seen.has(at);) {
      if (protectedIds.has(at)) {
        throw new ToolError(
          'conflict',
          `${step.node.path} is now inside a protected folder, so the batch did not change it`,
        );
      }
      seen.add(at);
      const [node] = await writes.get(at);
      at = node?.parentId;
    }
    chains.push([...seen]);
  }
  const [first = [], into] = chains;
  const refusal = limitRefusal(
    folderLimits ?? {},
    op.op === 'create'
      ? { op: op.op, into: first }
      : { op: op.op, from: first.slice(1), ...(into && { into }) },
  );
  if (refusal !== undefined) {
    throw new AccessDenied('not_offered', refusal);
  }
}

/** Every ID in a browser subtree below its top node. */
function insideOf(node: TreeNode): string[] {
  return (node.children ?? []).flatMap((child) => [child.id, ...insideOf(child)]);
}

/** A browser subtree's nodes by ID, each with its title, URL, and parent. */
function contentsOf(node: TreeNode, parentId?: string, into = new Map<string, NodeContent>()) {
  into.set(node.id, {
    id: node.id,
    title: node.title,
    ...(node.url !== undefined && { url: node.url }),
    ...(parentId !== undefined && { parentId }),
  });
  for (const child of node.children ?? []) {
    contentsOf(child, node.id, into);
  }
  return into;
}

export function batchTool(
  getTree: () => Promise<TreeNode[]>,
  writes: BookmarkWrites,
  /** The user's folder policy as it is now. */
  getPolicy: () => Promise<Partial<PolicyConfig>>,
): Tool {
  return {
    capability: capabilities,
    check: (args) => {
      checkSize(args);
      parse(validate.BatchArgs, args);
    },
    outside: async (args) => {
      const { operations, dryRun } = parse(validate.BatchArgs, args);
      return dryRun
        ? undefined
        : limitedBy(getTree, getPolicy, (tree) => checkLimits(tree, operations));
    },
    confirm: async (args) => {
      const { operations, dryRun } = parse(validate.BatchArgs, args);
      // Only deletes can remove items; skip reading the tree without them.
      if (
        dryRun ||
        (operations.length <= CONFIRM_OPERATIONS && !operations.some((op) => op.op === 'delete'))
      ) {
        return undefined;
      }
      // A batch that cannot run fails after the gate, as it would without
      // this check; `run` checks the size again either way.
      try {
        return largeChange(operations, plan(await getTree(), operations));
      } catch {
        return undefined;
      }
    },
    run: async (args, context): Promise<BatchResult> => {
      checkSize(args);
      const { operations, dryRun, stopOnError = true }: BatchArgs = parse(validate.BatchArgs, args);
      const tree = await getTree();
      // A result the hub would refuse is lost after the changes are made, so
      // planning refuses one before anything changes.
      const steps = plan(tree, operations);
      if (dryRun) {
        return {
          operations: steps.map((step, index) => outcome(step, index, 'planned', step.node)),
          complete: true,
        };
      }
      // The folders may have grown since the user saw the batch's size.
      const large = largeChange(operations, steps);
      if (large && (context.confirmed == null || large.removed > context.confirmed.removed)) {
        throw new ToolError(
          'conflict',
          `this batch now removes ${large.removed} items, more than the user confirmed; call it again to ask them`,
        );
      }

      const before = new Bookmarks(tree);
      let backupId: string | undefined;
      if (operations.some((op) => op.op !== 'create')) {
        backupId = await backup(before, context);
        // A change made while the backup uploaded is not in it, so
        // deleting it could not be undone. That covers everything a delete
        // would remove, including what earlier steps move into it.
        const removed = steps.flatMap((step) =>
          step.op.op === 'delete'
            ? [step.op.id, ...step.inside!].filter((id) => !id.startsWith('$'))
            : [],
        );
        const now = await getTree();
        // Folders the user protected meanwhile, or anything else that would
        // make the batch run differently.
        let replanned: Step[];
        try {
          replanned = plan(now, operations);
        } catch (error) {
          if (error instanceof ToolError && error.code === 'not_offered') {
            throw error;
          }
          throw new ToolError(
            'conflict',
            `the bookmarks changed while the backup was saved and nothing was changed: ${message(error)}`,
          );
        }
        checkUnchanged(before, new Bookmarks(now), removed);
        if (JSON.stringify(replanned) !== JSON.stringify(steps)) {
          throw new ToolError(
            'conflict',
            'the bookmarks changed while the backup was saved and nothing was changed; read them again and retry',
          );
        }
      }

      const ids = new Map<string, string>();
      const real = (id: string) => {
        if (!id.startsWith('$')) {
          return id;
        }
        const found = ids.get(id);
        if (found == null) {
          throw new ToolError('not_found', `${id} was not created`);
        }
        return found;
      };
      /** For describing results only, where an unmapped ID must not throw. */
      const shown = (id: string) => ids.get(id) ?? id;
      const describe = (node: BookmarkNode): BookmarkNode => ({
        ...node,
        id: shown(node.id),
        parentId: node.parentId == null ? null : shown(node.parentId),
      });

      const results: BatchOutcome[] = [];
      // After a failure the plan no longer matches the browser, so later
      // steps work from a reading taken then, kept up to date as they apply.
      let diverged = false;
      let live: Bookmarks | undefined;
      const diverge = async () => {
        if (!diverged) {
          diverged = true;
          live = await getTree().then(
            (now) => new Bookmarks(now),
            () => undefined,
          );
        }
      };
      const track = (change: (reading: Bookmarks) => void) => {
        try {
          if (live) {
            change(live);
          }
        } catch {
          live = undefined;
        }
      };
      const current = (id: string) => {
        try {
          return live?.node(id);
        } catch {
          return undefined;
        }
      };

      // The fields earlier steps wrote, as the browser stored them: it may
      // normalize a URL, which a later delete then expects. Only fields a
      // step wrote, so a sync edit to another field still shows.
      const applied = new Map<string, Stored>();
      for (const [index, step] of steps.entries()) {
        const fail = (error: unknown) =>
          results.push(outcome(step, index, 'failed', undefined, failure(error)));
        // Until an update succeeds, its fields are not what an earlier step
        // wrote, whichever way it fails.
        if (step.op.op === 'update') {
          const stored = applied.get(ids.get(step.op.id) ?? step.op.id);
          for (const field of Object.keys(changes(step.op))) {
            delete stored?.[field as keyof Stored];
          }
        }
        let prepared: Prepared;
        try {
          prepared = await prepare(step, writes, real, ids, applied, diverged, before.firefox);
          await checkFolders(step, prepared, real, ids, await getPolicy(), writes);
        } catch (error) {
          fail(error);
          // The folder limits refused it: access ended, as below.
          if (error instanceof AccessDenied) {
            break;
          }
          await diverge();
          if (stopOnError) {
            break;
          }
          continue;
        }
        // Checked after any read the step makes and right before its change.
        try {
          await context.recheck();
        } catch (error) {
          // Access ended; nothing after this may run.
          fail(error);
          break;
        }
        const was = step.op.op === 'delete' ? current(prepared.id) : undefined;
        let returned: TreeNode | undefined;
        try {
          returned = await write(step, writes, real, ids, prepared);
        } catch (error) {
          fail(error);
          await diverge();
          if (stopOnError) {
            break;
          }
          continue;
        }
        const id = returned?.id ?? prepared.id;
        if (returned && (step.op.op === 'create' || step.op.op === 'update')) {
          const written =
            step.op.op === 'create' ? ['title', 'url'] : Object.keys(changes(step.op));
          const stored = applied.get(id) ?? {};
          for (const field of written as (keyof Stored)[]) {
            if (returned[field] !== undefined) {
              stored[field] = returned[field];
            }
          }
          applied.set(id, stored);
        }
        switch (step.op.op) {
          case 'create': {
            const node: TreeNode = {
              id,
              title: returned!.title,
              ...(returned!.url !== undefined ? { url: returned!.url } : { children: [] }),
            };
            track((reading) => reading.plannedCreate(returned!.parentId!, node, returned!.index));
            break;
          }
          case 'update':
            track((reading) => reading.plannedUpdate(id, changes(step.op as UpdateOp)));
            break;
          case 'move':
            track((reading) => reading.plannedMove(id, returned!.parentId!, returned!.index));
            break;
          case 'delete':
            track((reading) => reading.plannedRemove(id));
        }
        const node = diverged
          ? ((step.op.op === 'delete' ? was : current(id)) ?? describe(step.node))
          : describe(step.node);
        results.push(outcome(step, index, 'applied', node));
      }

      fit(results);
      const complete =
        results.length === steps.length && results.every((r) => r.status === 'applied');
      return backupId == null
        ? { operations: results, complete }
        : { operations: results, complete, backupId };
    },
  };
}

type UpdateOp = Extract<BatchOp, { op: 'update' }>;

/** A node's fields as the browser stored them when a step wrote them. */
interface Stored {
  title?: string;
  url?: string;
}

function changes(op: UpdateOp): { title?: string; url?: string } {
  return {
    ...(op.title != null && { title: op.title }),
    ...(op.url != null && { url: op.url }),
  };
}

/** What a step will ask the browser, worked out right before it runs. */
interface Prepared {
  /** The browser ID it changes; for a create, its parent. */
  id: string;
  browserIndex?: number;
  /** For a delete: whether the folder has anything in it. */
  tree?: boolean;
}

async function prepare(
  step: Step,
  writes: BookmarkWrites,
  real: (id: string) => string,
  ids: Map<string, string>,
  /** Titles and URLs earlier steps stored, as the browser returned them. */
  applied: ReadonlyMap<string, Stored>,
  /** An earlier step failed, so the plan's positions may be wrong. */
  diverged: boolean,
  firefox: boolean,
): Promise<Prepared> {
  const { op } = step;
  switch (op.op) {
    case 'create':
      return { id: real(op.parentId) };
    case 'update':
      return { id: real(op.id) };
    case 'move': {
      const id = real(op.id);
      const parentId = op.parentId == null ? undefined : real(op.parentId);
      if (!diverged || op.index == null) {
        return { id, browserIndex: step.browserIndex };
      }
      // The planned Chromium index assumed every earlier step applied, so
      // ask the browser where the node is now; if it cannot say, fail.
      const [node] = await writes.getSubTree(id);
      const within = (parentId ?? node!.parentId) === node!.parentId;
      const later = within && !firefox && op.index > node!.index!;
      return { id, browserIndex: later ? op.index + 1 : op.index };
    }
    case 'delete': {
      const id = real(op.id);
      // Earlier steps may have failed, so check the browser holds exactly
      // what the plan expects to remove.
      const [actual] = await writes.getSubTree(id);
      const expected = new Set(
        step.inside!.map((each) => (each.startsWith('$') ? ids.get(each) : each)),
      );
      const found = insideOf(actual!);
      const differs = () => {
        if (found.length !== expected.size || found.some((each) => !expected.has(each))) {
          return true;
        }
        // A title or URL changed since the backup (by sync, say) would be
        // in neither the backup nor the browser once deleted.
        // The node's own parent too: sync may have moved it, perhaps into a
        // protected folder, which the batch must not delete from.
        const browser = contentsOf(actual!, actual!.parentId);
        const mapped = (each: string) => (each.startsWith('$') ? ids.get(each) : each);
        return step.contents!.some((want) => {
          const id = mapped(want.id) ?? want.id;
          const have = browser.get(id);
          // A step that stored this node said what the browser made of it.
          const stored = applied.get(id);
          const title = stored?.title ?? want.title;
          const url = stored?.url ?? want.url;
          return (
            have === undefined ||
            have.title !== title ||
            have.url !== url ||
            (want.parentId !== undefined && have.parentId !== mapped(want.parentId))
          );
        });
      };
      if (differs()) {
        throw new ToolError(
          'conflict',
          `${step.node.path} does not hold what the batch planned to delete, so it was not deleted`,
        );
      }
      return { id, tree: found.length > 0 };
    }
  }
}

async function write(
  step: Step,
  writes: BookmarkWrites,
  real: (id: string) => string,
  ids: Map<string, string>,
  prepared: Prepared,
): Promise<TreeNode | undefined> {
  const { op } = step;
  switch (op.op) {
    case 'create': {
      const created = await writes.create({
        parentId: prepared.id,
        title: op.title,
        ...(op.url != null && { url: op.url }),
        ...(op.index != null && { index: op.index }),
      });
      ids.set(step.planned!, created.id);
      return created;
    }
    case 'update':
      return writes.update(prepared.id, changes(op));
    case 'move':
      return writes.move(prepared.id, {
        ...(op.parentId != null && { parentId: real(op.parentId) }),
        ...(prepared.browserIndex != null && { index: prepared.browserIndex }),
      });
    case 'delete':
      await (prepared.tree ? writes.removeTree(prepared.id) : writes.remove(prepared.id));
      return undefined;
  }
}

function outcome(
  step: Step,
  index: number,
  status: BatchOutcome['status'],
  node?: BookmarkNode,
  error?: BatchOutcome['error'],
): BatchOutcome {
  const result: BatchOutcome = { index, op: step.op.op, status };
  if (step.op.op === 'create' && step.op.ref != null) {
    result.ref = step.op.ref;
  }
  if (node) {
    result.node = node;
  }
  if (error) {
    result.error = error;
  }
  return result;
}
