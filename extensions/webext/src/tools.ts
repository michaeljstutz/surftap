// Tool calls dispatch only into this static table of bundled handlers; the
// hub can name a tool but never supply code.
import { browser } from 'wxt/browser';
import type { Dispatch, ToolCall } from './connection';
import type { Capabilities } from './protocol';
import { describeRoots, type RootNode } from './roots';

type Handler = (args: unknown) => Promise<unknown>;

export class InvalidArgs extends Error {}

/** Builds the dispatcher over `handlers`, so tests can supply fakes. */
export function createDispatch(handlers: ReadonlyMap<string, Handler>): Dispatch {
  return async (call: ToolCall) => {
    const { callId } = call;
    const handler = handlers.get(call.tool);
    if (!handler) {
      return {
        type: 'call_error',
        callId,
        code: 'unknown_tool',
        message: `this extension has no tool ${call.tool}; update it`,
      };
    }
    try {
      return { type: 'call_result', callId, result: await handler(call.args) };
    } catch (error) {
      return {
        type: 'call_error',
        callId,
        code: error instanceof InvalidArgs ? 'invalid_args' : 'internal',
        message: error instanceof Error ? error.message : String(error),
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

export async function getCapabilities(
  args: unknown,
  getTree: () => Promise<RootNode[]> = () => browser.bookmarks.getTree(),
): Promise<Capabilities> {
  requireNoArgs(args);
  return { modules: ['bookmarks'], ...describeRoots(await getTree()) };
}

export const dispatch = createDispatch(
  new Map<string, Handler>([['surftap_get_capabilities', (args) => getCapabilities(args)]]),
);
