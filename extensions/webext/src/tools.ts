// Tool calls dispatch only into this static table of bundled handlers; the
// hub can name a tool but never supply code. Arguments are checked against
// the generated schema, and gated tools check access right before running.
import { browser } from 'wxt/browser';
import { AccessDenied, describeAccess, loadAccess, requireAccess, unlock } from './access';
import { Bookmarks, type TreeNode } from './bookmarks';
import type { Dispatch, SaveSnapshot, ToolCall } from './connection';
import { InvalidArgs, parse, ToolError, type Validator } from './errors';
import { browserWrites, mutationTools, type BookmarkWrites } from './mutations';
import type { Prompts } from './prompts';
import type { Capabilities, Capability, UnlockDuration } from './protocol';
import { validate } from './protocol';
import { describeRoots } from './roots';

export { InvalidArgs } from './errors';

/** Long enough for candidate lists; keeps an error inside one message. */
const MAX_ERROR_CHARS = 2000;

export interface Tool {
  /** Checked against the browser's access settings before every run. */
  capability?: Capability;
  /** Throws `InvalidArgs` for bad arguments, before the gate can prompt. */
  check?(args: unknown): void;
  run(args: unknown, context: ToolContext): Promise<unknown>;
}

export interface ToolContext {
  saveSnapshot: SaveSnapshot;
  /** Checks access again, for a tool about to change something after a wait. */
  recheck(): Promise<void>;
}

const noSnapshots: SaveSnapshot = () =>
  Promise.reject(new ToolError('internal', 'snapshots need a hub connection'));

export interface DispatchDeps {
  /** `approved`: the user approved this call in the browser. */
  requireAccess(capability: Capability, approved?: boolean): Promise<void>;
  /** Called once a call passes the gate; the returned function when it ends. */
  started?(call: ToolCall): () => void;
  /** Without prompts, calls that need approval fail with `approval_required`. */
  prompts?: Prompts;
  unlock?(duration: UnlockDuration, scope?: readonly Capability[]): Promise<unknown>;
}

/** Builds the dispatcher over `tools`, so tests can supply fakes. */
export function createDispatch(tools: ReadonlyMap<string, Tool>, deps: DispatchDeps): Dispatch {
  return async (call, onPending, saveSnapshot = noSnapshots) => {
    const { callId } = call;
    const tool = tools.get(call.tool);
    if (!tool) {
      return {
        type: 'call_error',
        callId,
        code: 'unknown_tool',
        message: `this extension has no tool ${call.tool}; update it`,
      };
    }
    const run = async (approved = false) => {
      const ended = deps.started?.(call);
      const { capability } = tool;
      const recheck = async () => {
        if (capability) {
          await deps.requireAccess(capability, approved);
        }
      };
      try {
        return await tool.run(call.args, { saveSnapshot, recheck });
      } finally {
        ended?.();
      }
    };
    try {
      tool.check?.(call.args);
      const { capability } = tool;
      if (!capability) {
        return { type: 'call_result', callId, result: await run() };
      }
      const epoch = deps.prompts?.epoch();
      try {
        await deps.requireAccess(capability);
      } catch (error) {
        const { prompts } = deps;
        if (!prompts || !(error instanceof AccessDenied) || error.code !== 'approval_required') {
          throw error;
        }
        const prompt = prompts.request(
          call,
          capability,
          epoch!,
          async ({ unlock, includeOthers }) => {
            if (unlock) {
              await deps.unlock?.(unlock, includeOthers ? undefined : [capability]);
            }
            await deps.requireAccess(capability, true);
            return run(true);
          },
        );
        onPending({
          requestId: prompt.info.requestId,
          expiresAt: new Date(prompt.info.expiresAt).toISOString(),
        });
        return { type: 'call_result', callId, result: await prompt.outcome };
      }
      return { type: 'call_result', callId, result: await run() };
    } catch (error) {
      return {
        type: 'call_error',
        callId,
        code: error instanceof ToolError ? error.code : 'internal',
        // toWellFormed: the cut may split a surrogate pair, which the hub rejects.
        message: (error instanceof Error ? error.message : String(error))
          .slice(0, MAX_ERROR_CHARS)
          .toWellFormed(),
      };
    }
  };
}

function requireNoArgs(args: unknown): void {
  if (
    typeof args !== 'object' ||
    args === null ||
    Array.isArray(args) ||
    Object.keys(args).length
  ) {
    throw new InvalidArgs('expected no arguments');
  }
}

type GetTree = () => Promise<TreeNode[]>;
const browserTree: GetTree = () => browser.bookmarks.getTree();

export async function getCapabilities(
  args: unknown,
  getTree: GetTree = browserTree,
  access = loadAccess,
): Promise<Capabilities> {
  requireNoArgs(args);
  const [tree, state] = await Promise.all([getTree(), access()]);
  return {
    modules: ['bookmarks'],
    ...describeRoots(tree),
    access: describeAccess(state, Date.now()),
  };
}

/** The bundled tools, reading bookmarks through `getTree`. */
export function bundledTools(
  getTree: GetTree = browserTree,
  writes: BookmarkWrites = browserWrites,
): Map<string, Tool> {
  const read = <T>(
    validator: Validator<T>,
    run: (bookmarks: Bookmarks, args: T) => unknown,
  ): Tool => ({
    capability: 'read',
    check: (args) => parse(validator, args),
    run: async (args) => run(new Bookmarks(await getTree()), parse(validator, args)),
  });
  return new Map<string, Tool>([
    ['surftap_get_capabilities', { run: (args) => getCapabilities(args, getTree) }],
    ['bookmarks_get_tree', read(validate.GetTreeArgs, (b, args) => b.getTree(args))],
    ['bookmarks_get_children', read(validate.GetChildrenArgs, (b, args) => b.getChildren(args))],
    ['bookmarks_get', read(validate.GetArgs, (b, args) => b.get(args))],
    ['bookmarks_search', read(validate.SearchArgs, (b, args) => b.search(args))],
    [
      'bookmarks_export_snapshot',
      {
        capability: 'read',
        check: (args) => parse(validate.ExportSnapshotArgs, args),
        run: async (args, { saveSnapshot }) => {
          const { note } = parse(validate.ExportSnapshotArgs, args);
          const nodes = new Bookmarks(await getTree()).flat();
          return saveSnapshot(note == null ? { nodes } : { note, nodes });
        },
      },
    ],
    ...mutationTools(getTree, writes),
  ]);
}

export function browserDispatch(deps: Omit<DispatchDeps, 'requireAccess' | 'unlock'>): Dispatch {
  return createDispatch(bundledTools(), {
    ...deps,
    requireAccess: (capability, approved) => requireAccess(capability, Date.now, approved),
    unlock: (duration, scope) => unlock(duration, Date.now(), scope),
  });
}
