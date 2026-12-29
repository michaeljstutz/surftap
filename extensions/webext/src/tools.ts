// Tool calls dispatch only into this static table of bundled handlers; the
// hub can name a tool but never supply code. Arguments are checked against
// the generated schema, and gated tools check access right before running.
import { browser } from 'wxt/browser';
import { AccessDenied, describeAccess, loadAccess, requireAccess, unlock } from './access';
import { Bookmarks, applyPolicy, type TreeNode } from './bookmarks';
import type { Dispatch, SaveBackup, ToolCall } from './connection';
import { InvalidArgs, parse, ToolError, type Validator } from './errors';
import { batchTool } from './batch';
import { browserWrites, mutationTools, type BookmarkWrites } from './mutations';
import type { LargeChange, Prompts } from './prompts';
import type { Access, Capabilities, Capability, PolicyConfig, UnlockDuration } from './protocol';
import { validate } from './protocol';
import { describeRoots } from './roots';

export { InvalidArgs } from './errors';

/** Least to most sensitive. */
const CAPABILITY_ORDER: readonly Capability[] = ['read', 'write', 'delete'];

/** Long enough for candidate lists; keeps an error inside one message. */
const MAX_ERROR_CHARS = 2000;

export interface Tool {
  /** Checked against the browser's access settings before every run; a
   * function gets the arguments, after `check` passes, and may name several
   * capabilities, all of which must allow the call. */
  capability?: Capability | ((args: unknown) => Capability | Capability[]);
  /** Throws `InvalidArgs` for bad arguments, before the gate can prompt. */
  check?(args: unknown): void;
  /** Why the user's folder limits refuse the call, if they do. Asked before
   * the gate, where it counts as the capability not being offered; `run` must
   * check the limits again. */
  outside?(args: unknown): Promise<string | undefined>;
  /** After the gate allows the call: the size of a change the user must
   * confirm, if it is that large. Such a call always prompts, even in an
   * unlock window. */
  confirm?(args: unknown): Promise<LargeChange | undefined>;
  run(args: unknown, context: ToolContext): Promise<unknown>;
}

export interface ToolContext {
  saveBackup: SaveBackup;
  /** Checks access again, for a tool about to change something after a wait. */
  recheck(): Promise<void>;
  /** The large change the user confirmed, if any. */
  confirmed?: LargeChange;
}

const noBackups: SaveBackup = () =>
  Promise.reject(new ToolError('internal', 'backups need a hub connection'));

export interface DispatchDeps {
  /** Checks every capability in one reading. `approved`: the user approved
   * this call in the browser. `outside`: from `Tool.outside`. */
  requireAccess(
    capabilities: readonly Capability[],
    approved?: boolean,
    outside?: string,
  ): Promise<void>;
  /** Called once a call passes the gate; the returned function when it ends. */
  started?(call: ToolCall): () => void;
  /** Without prompts, calls that need approval fail with `approval_required`. */
  prompts?: Prompts;
  unlock?(duration: UnlockDuration, scope?: readonly Capability[]): Promise<unknown>;
}

/** The caller ID the hub gives calls its admin starts. */
const ADMIN_CALLER_ID = 'admin';

/** Builds the dispatcher over `tools`, so tests can supply fakes. */
export function createDispatch(tools: ReadonlyMap<string, Tool>, deps: DispatchDeps): Dispatch {
  return async (call, onPending, saveBackup = noBackups) => {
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
    const run = async (needs: Capability[], approved = false, confirmed?: LargeChange) => {
      const ended = deps.started?.(call);
      const recheck = () => deps.requireAccess(needs, approved);
      try {
        return await tool.run(call.args, {
          saveBackup,
          recheck,
          ...(confirmed && { confirmed }),
        });
      } finally {
        ended?.();
      }
    };
    try {
      tool.check?.(call.args);
      const declared =
        typeof tool.capability === 'function' ? tool.capability(call.args) : tool.capability;
      const needs = CAPABILITY_ORDER.filter((c) => [declared ?? []].flat().includes(c));
      if (!needs.length) {
        return { type: 'call_result', callId, result: await run(needs) };
      }
      const epoch = deps.prompts?.epoch();
      const outside = await tool.outside?.(call.args);
      // Any refusal other than "ask the user" ends the call; the user is asked
      // only once every capability would allow it with their approval.
      const gate = async (): Promise<AccessDenied | undefined> => {
        try {
          await (outside === undefined
            ? deps.requireAccess(needs)
            : deps.requireAccess(needs, false, outside));
          return undefined;
        } catch (error) {
          if (
            !deps.prompts ||
            !(error instanceof AccessDenied) ||
            error.code !== 'approval_required'
          ) {
            throw error;
          }
          return error;
        }
      };
      let ask = await gate();
      const large = await tool.confirm?.(call.args);
      // The size check may read the whole tree; check again right before
      // running without a prompt.
      if (tool.confirm && !ask && !large) {
        ask = await gate();
      }
      // A change the hub's admin starts always prompts, even in an unlock
      // window: the user approves each one.
      const admin = call.callerId === ADMIN_CALLER_ID && needs.some((c) => c !== 'read');
      if ((large || admin) && !deps.prompts) {
        throw new AccessDenied(
          'approval_required',
          large
            ? 'this change is large enough to need the user to confirm it'
            : 'a change the hub admin starts needs the user to approve it',
        );
      }
      if (ask || large || admin) {
        const prompt = deps.prompts!.request(
          call,
          needs,
          epoch!,
          async ({ unlock, includeOthers }) => {
            if (unlock) {
              await deps.unlock?.(unlock, includeOthers ? undefined : needs);
            }
            await deps.requireAccess(needs, true);
            return run(needs, true, large);
          },
          large,
        );
        onPending({
          requestId: prompt.info.requestId,
          expiresAt: new Date(prompt.info.expiresAt).toISOString(),
        });
        return { type: 'call_result', callId, result: await prompt.outcome };
      }
      return { type: 'call_result', callId, result: await run(needs) };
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
/** The browser's tree as the user's policy shows it to agents, read fresh
 * for every call. */
const browserTree: GetTree = async () => {
  const [tree, state] = await Promise.all([browser.bookmarks.getTree(), loadAccess()]);
  return applyPolicy(tree, state.policy);
};

type GetPolicy = () => Promise<Partial<PolicyConfig>>;
/** The user's folder policy, read fresh for every use. */
const browserPolicy: GetPolicy = async () => (await loadAccess()).policy;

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
    access: describeAccess(state, Date.now(), new Bookmarks(tree).visibleLimits()),
  };
}

/** The access report the hub gets whenever it may have changed. */
export async function browserAccess(): Promise<Access> {
  const state = await loadAccess();
  const limits = state.policy.folderLimits
    ? new Bookmarks(applyPolicy(await browser.bookmarks.getTree(), state.policy)).visibleLimits()
    : {};
  return describeAccess(state, Date.now(), limits);
}

/** The bundled tools, reading bookmarks through `getTree`. */
export function bundledTools(
  getTree: GetTree = browserTree,
  writes: BookmarkWrites = browserWrites,
  getPolicy: GetPolicy = browserPolicy,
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
      'bookmarks_backup',
      {
        capability: 'read',
        check: (args) => parse(validate.BackupArgs, args),
        run: async (args, { saveBackup }) => {
          const { note } = parse(validate.BackupArgs, args);
          const nodes = new Bookmarks(await getTree()).flat();
          return saveBackup(note == null ? { nodes } : { note, nodes });
        },
      },
    ],
    ...mutationTools(getTree, writes, getPolicy),
    ['bookmarks_batch', batchTool(getTree, writes, getPolicy)],
  ]);
}

export function browserDispatch(deps: Omit<DispatchDeps, 'requireAccess' | 'unlock'>): Dispatch {
  return createDispatch(bundledTools(), {
    ...deps,
    requireAccess: (capabilities, approved, outside) =>
      requireAccess(capabilities, Date.now, approved, outside),
    unlock: (duration, scope) => unlock(duration, Date.now(), scope),
  });
}
