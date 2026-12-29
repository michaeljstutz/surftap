// In-memory browser windows and tabs, following what Chrome 159 does where
// the tab tools depend on it.
import { vi } from 'vite-plus/test';
import type { BrowserTab, BrowserWindow, GroupInfo, TabsApi } from '../tabs';

type FakeTab = BrowserTab & { id: number; holdsOpen?: boolean };

export function fakeTabs() {
  let nextId = 100;
  const windows: (BrowserWindow & { id: number })[] = [
    { id: 1, focused: true, incognito: false },
    { id: 2, focused: false, incognito: false },
    { id: 3, focused: false, incognito: true },
  ];
  const popup = 9;
  const groups: GroupInfo[] = [{ id: 50, windowId: 1, title: 'Docs', color: 'blue' }];
  const make = (id: number, windowId: number, url: string, more: Partial<FakeTab> = {}) => ({
    id,
    windowId,
    index: 0,
    active: false,
    pinned: false,
    incognito: windowId === 3,
    groupId: -1,
    url,
    title: `Title ${id}`,
    ...more,
  });
  let tabs: FakeTab[] = [
    make(10, 1, 'https://mail.example/', { pinned: true }),
    make(11, 1, 'https://a.example/x?q=1#f', { active: true }),
    make(12, 1, 'https://b.example/', { groupId: 50 }),
    make(13, 1, 'file:///home/me/secret.txt'),
    make(20, 2, 'https://c.example/', { active: true }),
    make(30, 3, 'https://private.example/', { active: true }),
    make(90, popup, 'https://popup.example/', { active: true }),
  ];
  const inWindow = (id: number) => tabs.filter((t) => t.windowId === id);
  const settle = () => {
    for (const id of new Set(tabs.map((t) => t.windowId))) {
      inWindow(id).forEach((t, index) => Object.assign(t, { index }));
    }
    for (let i = windows.length - 1; i >= 0; i--) {
      if (!inWindow(windows[i]!.id).length) {
        windows.splice(i, 1);
      }
    }
  };
  const insert = (tab: FakeTab, windowId: number, index: number) => {
    tabs = tabs.filter((t) => t !== tab);
    const there = inWindow(windowId);
    const pinned = there.filter((t) => t.pinned).length;
    const at = tab.pinned ? Math.min(index, pinned) : Math.max(index, pinned);
    there.splice(at, 0, tab);
    tab.pinned &&= tab.windowId === windowId;
    tab.windowId = windowId;
    tabs = [...tabs.filter((t) => t.windowId !== windowId), ...there];
    settle();
  };
  const find = (id: number) => {
    const tab = tabs.find((t) => t.id === id);
    if (!tab) {
      throw new Error(`No tab with id: ${id}.`);
    }
    return tab;
  };
  settle();
  const api = {
    normalWindows: vi.fn(async () => structuredClone(windows)),
    lastFocusedWindow: vi.fn(async () => structuredClone(windows.find((w) => w.focused)!)),
    createWindow: vi.fn(async (urls: string[], focused: boolean) => {
      const id = nextId++;
      windows.push({ id, focused, incognito: false });
      tabs.push(...urls.map((url, i) => make(nextId++, id, url, { active: i === 0 })));
      settle();
      return structuredClone(inWindow(id));
    }),
    tabs: vi.fn(async () => structuredClone(tabs)),
    tab: vi.fn(async (id: number) => structuredClone(find(id))),
    create: vi.fn(async (d: { windowId: number; url: string; active: boolean }) => {
      const tab = make(nextId++, d.windowId, '', { pendingUrl: d.url, active: d.active });
      tabs.push(tab);
      settle();
      return structuredClone(tab);
    }),
    move: vi.fn(async (id: number, to: { windowId: number; index: number }) =>
      insert(find(id), to.windowId, to.index),
    ),
    remove: vi.fn(async (id: number) => {
      const tab = find(id);
      if (tab.holdsOpen) {
        await new Promise(() => {});
      }
      tabs = tabs.filter((t) => t !== tab);
      settle();
    }),
    groups: vi.fn(async () => structuredClone(groups)),
    group: vi.fn(async (ids: number[], into: { groupId: number } | { windowId: number }) => {
      const id = 'groupId' in into ? into.groupId : nextId++;
      if ('windowId' in into) {
        groups.push({ id, windowId: into.windowId, title: '', color: 'grey' });
      }
      ids.forEach((tab) => Object.assign(find(tab), { groupId: id }));
      return id;
    }),
    updateGroup: vi.fn(async (id: number, changes: Partial<GroupInfo>) =>
      Object.assign(
        groups.find((g) => g.id === id)!,
        changes,
      ),
    ),
    leaving: new Set<number>(),
  } satisfies TabsApi;
  return { api, windows, find, order: (id: number) => inWindow(id).map((t) => t.id) };
}
