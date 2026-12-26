// Tool calls dispatch only into this static table of bundled handlers; the
// hub can name a tool but never supply code. Arguments are checked against
// the generated schema, and gated tools check access right before running.
import { browser } from 'wxt/browser';
import { describeAccess, loadAccess, requireAccess } from './access';
import { Bookmarks, type TreeNode } from './bookmarks';
import type { Dispatch, ToolCall } from './connection';
import { InvalidArgs, ToolError } from './errors';
import type { Capabilities, Capability } from './protocol';
import { validate } from './protocol';
import { describeRoots } from './roots';

export { InvalidArgs } from './errors';

/** Long enough for candidate lists; keeps an error inside one message. */
const MAX_ERROR_CHARS = 2000;

export interface Tool {
  /** Checked against the browser's access settings before every run. */
  capability?: Capability;
  run(args: unknown): Promise<unknown>;
}

export interface DispatchDeps {
  requireAccess(capability: Capability): Promise<void>;
  /** Called once a call passes the gate; the returned function when it ends. */
  started?(call: ToolCall): () => void;
}

/** Builds the dispatcher over `tools`, so tests can supply fakes. */
export function createDispatch(tools: ReadonlyMap<string, Tool>, deps: DispatchDeps): Dispatch {
  return async (call: ToolCall) => {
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
    let ended: (() => void) | undefined;
    try {
      if (tool.capability) {
        await deps.requireAccess(tool.capability);
      }
      ended = deps.started?.(call);
      return { type: 'call_result', callId, result: await tool.run(call.args) };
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
    } finally {
      ended?.();
    }
  };
}

interface Validator<T> {
  (data: unknown): data is T;
  errors?: { instancePath: string; message?: string }[] | null;
}

function parse<T>(validator: Validator<T>, args: unknown): T {
  if (!validator(args)) {
    const detail = validator.errors
      ?.map((error) => `${error.instancePath || 'arguments'} ${error.message ?? 'invalid'}`)
      .join('; ');
    throw new InvalidArgs(detail ?? 'invalid arguments');
  }
  return args;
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
export function bundledTools(getTree: GetTree = browserTree): Map<string, Tool> {
  const read = (run: (bookmarks: Bookmarks, args: unknown) => unknown): Tool => ({
    capability: 'read',
    run: async (args) => run(new Bookmarks(await getTree()), args),
  });
  return new Map<string, Tool>([
    ['surftap_get_capabilities', { run: (args) => getCapabilities(args, getTree) }],
    ['bookmarks_get_tree', read((b, args) => b.getTree(parse(validate.GetTreeArgs, args)))],
    [
      'bookmarks_get_children',
      read((b, args) => b.getChildren(parse(validate.GetChildrenArgs, args))),
    ],
    ['bookmarks_get', read((b, args) => b.get(parse(validate.GetArgs, args)))],
    ['bookmarks_search', read((b, args) => b.search(parse(validate.SearchArgs, args)))],
  ]);
}

export function browserDispatch(started: DispatchDeps['started']): Dispatch {
  return createDispatch(bundledTools(), { requireAccess: (c) => requireAccess(c), started });
}
