// Tab and window tools. Agents see and change tabs only through a `Tabs`
// snapshot, which leaves out incognito windows and any window that is not a
// normal one, such as a popup.
import { browser } from 'wxt/browser';
import { InvalidArgs, ToolError } from './errors';
import type { ToolContext } from './tools';

/** As many as Chrome's recently closed list holds, so one call's tabs can all
 * be reopened from it. */
export const MAX_CLOSE = 25;
export const MAX_OPEN = 25;

/** A page's "Leave site?" prompt holds its tab open until the user answers. */
const CLOSE_WAIT_MS = 3000;

export type GroupColor =
  | 'grey'
  | 'blue'
  | 'red'
  | 'yellow'
  | 'green'
  | 'pink'
  | 'purple'
  | 'cyan'
  | 'orange';

export interface BrowserWindow {
  id?: number;
  focused: boolean;
  incognito: boolean;
}

export interface BrowserTab {
  id?: number;
  windowId: number;
  index: number;
  active: boolean;
  pinned: boolean;
  incognito: boolean;
  groupId?: number;
  url?: string;
  pendingUrl?: string;
  title?: string;
}

export interface GroupInfo {
  id: number;
  windowId: number;
  title?: string;
  color: GroupColor;
}

/** The browser calls the tab tools make. */
export interface TabsApi {
  normalWindows(): Promise<BrowserWindow[]>;
  lastFocusedWindow(): Promise<BrowserWindow>;
  createWindow(urls: string[], focused: boolean): Promise<BrowserTab[]>;
  tabs(): Promise<BrowserTab[]>;
  tab(id: number): Promise<BrowserTab>;
  create(details: { windowId: number; url: string; active: boolean }): Promise<BrowserTab>;
  move(id: number, to: { windowId: number; index: number }): Promise<unknown>;
  remove(id: number): Promise<void>;
  groups(): Promise<GroupInfo[]>;
  group(tabIds: number[], into: { groupId: number } | { windowId: number }): Promise<number>;
  updateGroup(id: number, changes: { title?: string; color?: GroupColor }): Promise<unknown>;
  /** Tabs told to close that may yet do so. One whose page asks "Leave site?"
   * stays here even if the user stays, because Chrome never says so. */
  leaving: Set<number>;
}

type Ids = [number, ...number[]];

export const browserTabs: TabsApi = {
  normalWindows: () => browser.windows.getAll({ windowTypes: ['normal'] }),
  lastFocusedWindow: () => browser.windows.getLastFocused({ windowTypes: ['normal'] }),
  createWindow: async (url, focused) =>
    (await browser.windows.create({ url, focused, incognito: false }))?.tabs ?? [],
  tabs: () => browser.tabs.query({}),
  tab: (id) => browser.tabs.get(id),
  create: (details) => browser.tabs.create(details),
  move: (id, to) => browser.tabs.move(id, to),
  remove: (id) => browser.tabs.remove(id),
  groups: () => browser.tabGroups.query({}),
  group: (ids, into) =>
    browser.tabs.group({
      tabIds: ids as Ids,
      ...('groupId' in into ? into : { createProperties: into }),
    }),
  updateGroup: (id, changes) => browser.tabGroups.update(id, changes),
  leaving: new Set(),
};

export interface WindowInfo {
  id: number;
  focused: boolean;
  tabCount: number;
}

export interface TabInfo {
  id: number;
  windowId: number;
  index: number;
  active: boolean;
  pinned: boolean;
  groupId?: number;
  /** `http` and `https` pages only, without any username or password. */
  url?: string;
  title?: string;
  /** In place of `url` and `title` for any other page, e.g. `chrome`. */
  scheme?: string;
}

export interface OpenArgs {
  urls: string[];
  windowId?: number | null;
  active?: boolean | null;
}
export interface MoveTabsArgs {
  tabIds: number[];
  windowId?: number | null;
  index?: number | null;
}
export interface GroupArgs {
  tabIds: number[];
  groupId?: number | null;
  title?: string | null;
  color?: GroupColor | null;
}
export interface CloseArgs {
  /** `url` as `tabs_list` gave it, absent for a tab listed with a `scheme`. */
  tabs: { id: number; url?: string | null }[];
}

type SnapshotTab = BrowserTab & { id: number };

function isWeb(url: URL): boolean {
  return url.protocol === 'http:' || url.protocol === 'https:';
}

function withoutCredentials(url: URL): string {
  const clean = new URL(url);
  clean.username = '';
  clean.password = '';
  return clean.href;
}

function rawUrl(tab: BrowserTab): string {
  return tab.url || tab.pendingUrl || '';
}

function webUrl(tab: BrowserTab): string | undefined {
  const url = URL.parse(rawUrl(tab));
  return url && isWeb(url) ? withoutCredentials(url) : undefined;
}

export function describeTab(tab: SnapshotTab): TabInfo {
  const { id, windowId, index, active, pinned } = tab;
  const info: TabInfo = { id, windowId, index, active, pinned };
  if (tab.groupId !== undefined && tab.groupId >= 0) {
    info.groupId = tab.groupId;
  }
  const url = webUrl(tab);
  if (url !== undefined) {
    return { ...info, url, ...(tab.title && { title: tab.title }) };
  }
  const scheme = URL.parse(rawUrl(tab))?.protocol.slice(0, -1);
  return { ...info, ...(scheme && { scheme }) };
}

/** Whether `tab` still shows the page a close names. */
export function showsPage(tab: SnapshotTab, url: string | null | undefined): boolean {
  const now = webUrl(tab);
  if (now === undefined || url == null) {
    return now === undefined && url == null;
  }
  const expected = URL.parse(url);
  return expected !== null && withoutCredentials(expected) === now;
}

const notFound = (what: string, id: number) =>
  new ToolError('not_found', `no ${what} has ID ${id}; list again for current IDs`);

/** Everything agents may see, as of one read. */
export class Tabs {
  private constructor(
    readonly windows: (BrowserWindow & { id: number })[],
    /** In window and then tab order. */
    readonly tabs: SnapshotTab[],
    readonly groups: GroupInfo[],
    private readonly leaving: ReadonlySet<number>,
  ) {}

  static async read(api: TabsApi): Promise<Tabs> {
    const [windows, tabs, groups] = await Promise.all([
      api.normalWindows(),
      api.tabs(),
      api.groups(),
    ]);
    const shown = windows.filter(
      (w): w is BrowserWindow & { id: number } => w.id !== undefined && !w.incognito,
    );
    const order = new Map(shown.map((w, i) => [w.id, i]));
    return new Tabs(
      shown,
      tabs
        .filter(
          (t): t is SnapshotTab => t.id !== undefined && !t.incognito && order.has(t.windowId),
        )
        .sort((a, b) => order.get(a.windowId)! - order.get(b.windowId)! || a.index - b.index),
      groups.filter((g) => order.has(g.windowId)),
      api.leaving,
    );
  }

  inWindow(id: number): SnapshotTab[] {
    if (!this.windows.some((w) => w.id === id)) {
      throw notFound('window', id);
    }
    return this.tabs.filter((t) => t.windowId === id);
  }

  tab(id: number): SnapshotTab {
    const tab = this.tabs.find((t) => t.id === id);
    if (!tab) {
      throw notFound('tab', id);
    }
    return tab;
  }

  group(id: number): GroupInfo {
    const group = this.groups.find((g) => g.id === id);
    if (!group) {
      throw notFound('tab group', id);
    }
    return group;
  }

  /** Windows left with no tabs once the tabs in `ids` leave them. */
  emptiedBy(ids: readonly number[]): number[] {
    const leaving = new Set(ids);
    return this.windows
      .map((w) => w.id)
      .filter((id) => {
        const tabs = this.tabs.filter((t) => t.windowId === id);
        return tabs.length > 0 && tabs.every((t) => leaving.has(t.id));
      });
  }

  /** Whether closing `ids` could leave no normal window, once tabs already
   * told to close are gone too. */
  closesLastWindow(ids: readonly number[]): boolean {
    return this.tabs.every((t) => ids.includes(t.id) || this.leaving.has(t.id));
  }
}

function checkDistinct(ids: readonly number[]): void {
  if (new Set(ids).size !== ids.length) {
    throw new InvalidArgs('a tab is listed more than once');
  }
}

/** The URLs to open as the browser will read them, so the card and the
 * browser cannot disagree. */
export function checkOpen({ urls }: OpenArgs): string[] {
  return urls.map((text) => {
    const url = URL.parse(text);
    if (!url) {
      throw new InvalidArgs(`url ${JSON.stringify(text)} is not a valid URL`);
    }
    if (!isWeb(url)) {
      throw new InvalidArgs(`url must be http or https, not ${url.protocol}`);
    }
    if (url.username || url.password) {
      throw new InvalidArgs('url must not contain a username or password');
    }
    return url.href;
  });
}

export function checkMoveTabs({ tabIds, windowId, index }: MoveTabsArgs): void {
  checkDistinct(tabIds);
  if (windowId == null && index == null) {
    throw new InvalidArgs('give windowId, index, or both');
  }
}

export function checkGroup({ tabIds, groupId, title, color }: GroupArgs): void {
  checkDistinct(tabIds);
  if (groupId != null && (title != null || color != null)) {
    throw new InvalidArgs('title and color are for a new group; leave them out with groupId');
  }
}

export function checkClose({ tabs }: CloseArgs): void {
  checkDistinct(tabs.map((t) => t.id));
}

export async function listWindows(api: TabsApi): Promise<{ windows: WindowInfo[] }> {
  const now = await Tabs.read(api);
  return {
    windows: now.windows.map(({ id, focused }) => ({
      id,
      focused,
      tabCount: now.inWindow(id).length,
    })),
  };
}

export async function listTabs(
  api: TabsApi,
  { windowId }: { windowId?: number | null },
): Promise<{ tabs: TabInfo[]; groups: GroupInfo[] }> {
  const now = await Tabs.read(api);
  const tabs = windowId == null ? now.tabs : now.inWindow(windowId);
  return {
    tabs: tabs.map(describeTab),
    groups: now.groups
      .filter((g) => windowId == null || g.windowId === windowId)
      .map(({ id, windowId, title, color }) => ({
        id,
        windowId,
        ...(title && { title }),
        color,
      })),
  };
}

type Recheck = Pick<ToolContext, 'recheck'>;

/** The window new tabs go to by default, or `undefined` if none is open. The
 * last focused window may be an incognito one. */
async function defaultWindow(api: TabsApi, now: Tabs): Promise<number | undefined> {
  const last = await api.lastFocusedWindow().catch(() => undefined);
  return (now.windows.find((w) => w.id === last?.id) ?? now.windows[0])?.id;
}

export async function openTabs(
  api: TabsApi,
  args: OpenArgs,
  { recheck }: Recheck,
): Promise<{ tabs: TabInfo[]; failed: { url: string; message: string }[] }> {
  const urls = checkOpen(args);
  const now = await Tabs.read(api);
  if (args.windowId != null) {
    now.inWindow(args.windowId);
  }
  const windowId = args.windowId ?? (await defaultWindow(api, now));
  const tabs: TabInfo[] = [];
  const failed: { url: string; message: string }[] = [];
  const opened = (tab: BrowserTab) => tabs.push(describeTab(tab as SnapshotTab));
  const reason = (error: unknown) => (error instanceof Error ? error.message : String(error));
  if (windowId === undefined) {
    await recheck();
    (await api.createWindow(urls, args.active === true)).forEach(opened);
    return { tabs, failed };
  }
  for (const [i, url] of urls.entries()) {
    try {
      await recheck();
    } catch (error) {
      if (!tabs.length) {
        throw error;
      }
      failed.push(...urls.slice(i).map((rest) => ({ url: rest, message: reason(error) })));
      break;
    }
    try {
      opened(await api.create({ windowId, url, active: args.active === true && i === 0 }));
    } catch (error) {
      failed.push({ url, message: reason(error) });
    }
  }
  return { tabs, failed };
}

/** Moves one tab to just after `anchor`, or first in the window without one. */
async function placeAfter(
  api: TabsApi,
  { id, pinned }: SnapshotTab,
  windowId: number,
  anchor: number | undefined,
  { recheck }: Recheck,
): Promise<void> {
  await recheck();
  const [tab, after] = await Promise.all([
    api.tab(id),
    anchor === undefined ? undefined : api.tab(anchor),
  ]);
  if (tab.pinned !== pinned) {
    throw new ToolError(
      'conflict',
      `tab ${id} was ${pinned ? 'unpinned' : 'pinned'} during the move, which stopped there; list the tabs again`,
    );
  }
  // `index` counts positions once the tab has left its old one.
  const shifts = after && tab.windowId === after.windowId && tab.index < after.index;
  await api.move(id, { windowId, index: after ? after.index + (shifts ? 0 : 1) : 0 });
}

/** Moves tabs side by side, in the order given. One at a time, because
 * Chrome does not keep several tabs together when they move right within their
 * own window. */
export async function moveTabs(
  api: TabsApi,
  args: MoveTabsArgs,
  context: Recheck,
): Promise<{ tabs: TabInfo[] }> {
  checkMoveTabs(args);
  const now = await Tabs.read(api);
  const moving = args.tabIds.map((id) => now.tab(id));
  const windowId = args.windowId ?? moving[0]!.windowId;
  if (args.windowId == null && moving.some((t) => t.windowId !== windowId)) {
    throw new InvalidArgs('the tabs are in different windows; give the windowId to move them to');
  }
  const pinned = moving.filter((t) => t.pinned);
  if (pinned.length && pinned.length < moving.length) {
    throw new InvalidArgs('pinned tabs always come first; move them and other tabs separately');
  }
  if (pinned.some((t) => t.windowId !== windowId)) {
    throw new InvalidArgs('moving a pinned tab to another window would unpin it; leave it out');
  }
  const staying = now.inWindow(windowId).filter((t) => !args.tabIds.includes(t.id));
  const before = Math.min(args.index ?? staying.length, staying.length);
  let anchor = staying[before - 1]?.id;
  for (const tab of moving) {
    await placeAfter(api, tab, windowId, anchor, context);
    anchor = tab.id;
  }
  const after = await Tabs.read(api);
  return { tabs: args.tabIds.map((id) => describeTab(after.tab(id))) };
}

export async function groupTabs(
  api: TabsApi,
  args: GroupArgs,
  { recheck }: Recheck,
): Promise<{ group: GroupInfo; tabs: TabInfo[] }> {
  checkGroup(args);
  // Before the read, so what follows is checked against the tabs as they are.
  await recheck();
  const now = await Tabs.read(api);
  const joining = args.tabIds.map((id) => now.tab(id));
  const windowId = args.groupId == null ? joining[0]!.windowId : now.group(args.groupId).windowId;
  if (joining.some((t) => t.windowId !== windowId)) {
    throw new InvalidArgs('a group is in one window; use tabs_move to bring its tabs there first');
  }
  const pinned = joining.filter((t) => t.pinned).map((t) => t.id);
  if (pinned.length) {
    throw new InvalidArgs(`grouping would unpin tabs ${pinned.join(', ')}; leave them out`);
  }
  // Chrome puts a new group in its current window unless given one.
  const id = await api.group(
    args.tabIds,
    args.groupId == null ? { windowId } : { groupId: args.groupId },
  );
  if (args.title != null || args.color != null) {
    await recheck();
    await api.updateGroup(id, {
      ...(args.title != null && { title: args.title }),
      ...(args.color != null && { color: args.color }),
    });
  }
  const after = await listTabs(api, { windowId });
  return {
    group: after.groups.find((g) => g.id === id)!,
    tabs: after.tabs.filter((t) => args.tabIds.includes(t.id)),
  };
}

/** Why a close cannot go ahead as things are, if it cannot. */
export function closeRefusal(now: Tabs, { tabs }: CloseArgs): ToolError | undefined {
  const changed = tabs.filter(({ id, url }) => {
    const tab = now.tabs.find((t) => t.id === id);
    return !tab || !showsPage(tab, url);
  });
  if (changed.length) {
    return pagesChanged(changed.map((t) => t.id));
  }
  if (now.closesLastWindow(tabs.map((t) => t.id))) {
    return new InvalidArgs(
      'this could close the last window, which can quit the browser; leave a tab open',
    );
  }
  return undefined;
}

const pagesChanged = (ids: readonly number[]) =>
  new ToolError(
    'conflict',
    `tabs ${ids.join(', ')} are gone or show another page, so nothing was closed; list the tabs again`,
  );

/** What an approval of a close covers, taken with its card. */
export interface CloseApproval {
  /** The page the card showed for each tab. */
  pages: ReadonlyMap<number, string>;
  /** Set when the card said nothing would close. */
  refusal?: ToolError;
}

export function closeApproval(now: Tabs, args: CloseArgs): CloseApproval {
  const ids = new Set(args.tabs.map((t) => t.id));
  const pages = new Map(now.tabs.filter((t) => ids.has(t.id)).map((t) => [t.id, rawUrl(t)]));
  const refusal = closeRefusal(now, args);
  return { pages, ...(refusal && { refusal }) };
}

// Closes run one at a time, so each sees what the one before it closed.
let closes: Promise<unknown> = Promise.resolve();

/** Closes the tabs if every one still shows the page the call names and, when
 * the user approved the call, the page its card showed. */
export function closeTabs(
  ...args: Parameters<typeof closeNow>
): Promise<{ closed: TabInfo[]; stillOpen: number[] }> {
  const run = closes.then(() => closeNow(...args));
  closes = run.catch(() => {});
  return run;
}

async function closeNow(
  api: TabsApi,
  args: CloseArgs,
  { recheck }: Recheck,
  approval?: CloseApproval,
  waitMs = CLOSE_WAIT_MS,
): Promise<{ closed: TabInfo[]; stillOpen: number[] }> {
  checkClose(args);
  if (approval?.refusal) {
    throw approval.refusal;
  }
  await recheck();
  // Nothing may wait between this read and the closes: the checks hold only
  // for the tabs as they are now.
  const now = await Tabs.read(api);
  const refusal = closeRefusal(now, args);
  if (refusal) {
    throw refusal;
  }
  const closing = args.tabs.map(({ id }) => now.tab(id));
  const changed = closing.filter((t) => approval && approval.pages.get(t.id) !== rawUrl(t));
  if (changed.length) {
    throw pagesChanged(changed.map((t) => t.id));
  }
  // One call per tab: a single call waits on every tab, and fails if one has
  // gone even though it closed the others.
  const removals = Promise.allSettled(
    closing.map(({ id }) => {
      api.leaving.add(id);
      return api.remove(id);
    }),
  );
  let timer: ReturnType<typeof setTimeout>;
  const timeout = new Promise((resolve) => (timer = setTimeout(resolve, waitMs)));
  await Promise.race([removals, timeout]).finally(() => clearTimeout(timer));
  const open = new Set((await api.tabs()).map((t) => t.id));
  return {
    closed: closing.filter((t) => !open.has(t.id)).map(describeTab),
    stillOpen: closing.filter((t) => open.has(t.id)).map((t) => t.id),
  };
}
