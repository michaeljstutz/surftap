// What an approval card says about a tab call. It reads the tabs itself
// instead of repeating the agent's words, and never throws: a problem the
// agent has not been cleared to learn about goes on the card.
import type { CloseArgs, GroupArgs, MoveTabsArgs, OpenArgs, TabInfo, Tabs } from './tabs';
import { checkOpen, closeRefusal, describeTab, showsPage } from './tabs';

export interface TabLine {
  /** The URL's origin, shown ahead of anything the page chose. */
  site?: string;
  url: string;
  title?: string;
  /** Such as `pinned`. */
  marks: string[];
}

export interface TabCard {
  summary: string;
  tabs: TabLine[];
  notes: string[];
}

const count = (n: number, what: string) => `${n} ${what}${n === 1 ? '' : 's'}`;

/** Page-chosen text without the characters that hide or reorder what is
 * around them. */
export function plainText(text: string): string {
  return text.replace(/[\p{Cc}\u061c\u200b\u200e\u200f\u202a-\u202e\u2066-\u2069]/gu, '');
}

function urlLine(url: string, title: string | undefined, marks: string[]): TabLine {
  const site = URL.parse(url)?.origin;
  return {
    ...(site && site !== 'null' && { site }),
    url: plainText(url),
    ...(title && { title: plainText(title) }),
    marks,
  };
}

function tabLine(now: Tabs, id: number): TabLine {
  const tab = now.tabs.find((t) => t.id === id);
  if (!tab) {
    return { url: `tab ${id}`, marks: ['no longer open'] };
  }
  const info: TabInfo = describeTab(tab);
  // The user may see what an agent may not: a page that is not a web page.
  const url = info.url ?? (tab.url || tab.pendingUrl || 'blank page');
  return urlLine(url, tab.title, tab.pinned ? ['pinned'] : []);
}

function windowName(now: Tabs, id: number): string | undefined {
  const active = now.tabs.find((t) => t.windowId === id && t.active);
  if (!active) {
    return undefined;
  }
  const { site, url } = tabLine(now, active.id);
  return `the window showing ${site ?? url}`;
}

function closedWindows(now: Tabs, ids: readonly number[]): string[] {
  const emptied = now.emptiedBy(ids).length;
  return emptied ? [`Closes ${count(emptied, 'whole window')}.`] : [];
}

export function openCard(now: Tabs, args: OpenArgs): TabCard {
  const urls = checkOpen(args);
  const notes: string[] = [];
  if (args.windowId != null) {
    const name = windowName(now, args.windowId);
    notes.push(name ? `Opens in ${name}.` : 'The window is no longer open, so this will fail.');
  } else if (!now.windows.length) {
    notes.push('Opens a new window.');
  }
  notes.push('Each site loads with your logins and sees its full address.');
  return {
    summary: `Open ${count(urls.length, 'tab')}`,
    tabs: urls.map((url) => urlLine(url, undefined, [])),
    notes,
  };
}

export function moveCard(now: Tabs, { tabIds, windowId, index }: MoveTabsArgs): TabCard {
  const notes: string[] = [];
  if (windowId != null) {
    const name = windowName(now, windowId);
    notes.push(name ? `Moves to ${name}.` : 'The window is no longer open, so this will fail.');
    const leaving = tabIds.filter((id) =>
      now.tabs.some((t) => t.id === id && t.windowId !== windowId),
    );
    notes.push(...closedWindows(now, leaving));
  }
  notes.push(index == null ? 'Goes to the end.' : `Goes to position ${index + 1}.`);
  return {
    summary: `Move ${count(tabIds.length, 'tab')}`,
    tabs: tabIds.map((id) => tabLine(now, id)),
    notes,
  };
}

export function groupCard(now: Tabs, { tabIds, groupId, title, color }: GroupArgs): TabCard {
  const group = now.groups.find((g) => g.id === groupId);
  const named = (text: string | null | undefined) => (text ? ` "${plainText(text)}"` : '');
  const note =
    groupId == null
      ? `Makes a new group${named(title)}${color ? ` (${color})` : ''}.`
      : group
        ? `Adds to the group${named(group.title)} (${group.color}).`
        : 'The group is no longer there, so this will fail.';
  return {
    summary: `Group ${count(tabIds.length, 'tab')}`,
    tabs: tabIds.map((id) => tabLine(now, id)),
    notes: [note],
  };
}

export function closeCard(now: Tabs, args: CloseArgs): TabCard {
  const ids = args.tabs.map((t) => t.id);
  const lines = args.tabs.map(({ id, url }) => {
    const line = tabLine(now, id);
    const tab = now.tabs.find((t) => t.id === id);
    return tab && !showsPage(tab, url) ? { ...line, marks: [...line.marks, 'changed'] } : line;
  });
  const refusal = closeRefusal(now, args);
  const notes = !refusal
    ? [
        ...closedWindows(now, ids),
        'You can reopen these from recently closed tabs, but may lose what you typed in them.',
      ]
    : refusal.code === 'conflict'
      ? ['Some tabs changed or closed since the agent looked, so nothing will close.']
      : ['This could close your last window, so nothing will close.'];
  return { summary: `Close ${count(ids.length, 'tab')}`, tabs: lines, notes };
}
