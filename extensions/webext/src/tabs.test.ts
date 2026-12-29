import { describe, expect, it, vi } from 'vite-plus/test';
import { fakeTabs } from './testing/fake-tabs';
import {
  checkOpen,
  closeApproval,
  closeTabs,
  groupTabs,
  listTabs,
  listWindows,
  moveTabs,
  openTabs,
  Tabs,
} from './tabs';

const setup = () => ({ ...fakeTabs(), recheck: vi.fn(async () => {}) });
const A = { id: 11, url: 'https://a.example/x?q=1#f' };
const B = { id: 12, url: 'https://b.example/' };

describe('listing tabs', () => {
  it('leaves out incognito and popup windows', async () => {
    const { api } = setup();
    expect(await listWindows(api)).toEqual({
      windows: [
        { id: 1, focused: true, tabCount: 4 },
        { id: 2, focused: false, tabCount: 1 },
      ],
    });
    const { tabs, groups } = await listTabs(api, {});
    expect(tabs.map((t) => t.id)).toEqual([10, 11, 12, 13, 20]);
    expect(groups).toEqual([{ id: 50, windowId: 1, title: 'Docs', color: 'blue' }]);
  });

  it('answers for an incognito window as for one that does not exist', async () => {
    const { api } = setup();
    for (const windowId of [3, 9, 77]) {
      await expect(listTabs(api, { windowId })).rejects.toMatchObject({
        code: 'not_found',
        message: `no window has ID ${windowId}; list again for current IDs`,
      });
    }
  });

  it('gives web pages in full but only the scheme of others', async () => {
    const { api, find } = setup();
    find(12).url = 'https://user:pw@b.example/?q=1';
    const { tabs } = await listTabs(api, { windowId: 1 });
    expect(tabs[1]).toMatchObject({ url: A.url, title: 'Title 11' });
    expect(tabs[2]).toMatchObject({ url: 'https://b.example/?q=1', groupId: 50 });
    expect(tabs[3]).toEqual({
      id: 13,
      windowId: 1,
      index: 3,
      active: false,
      pinned: false,
      scheme: 'file',
    });
  });
});

describe('opening tabs', () => {
  it('refuses anything but plain http and https', () => {
    for (const url of [
      'javascript:alert(1)',
      'file:///etc/hosts',
      'chrome://settings',
      'view-source:https://a.example/',
      'https://user:pw@a.example/',
      'https://bank.example@a.example/',
      'nope',
    ]) {
      expect(() => checkOpen({ urls: ['https://ok.example/', url] }), url).toThrow();
    }
  });

  it('opens in the background and reports what loads', async () => {
    const { api, recheck } = setup();
    const { tabs, failed } = await openTabs(api, { urls: ['https://n.example'] }, { recheck });
    expect(tabs).toMatchObject([{ windowId: 1, url: 'https://n.example/', active: false }]);
    expect(failed).toEqual([]);
    expect(recheck).toHaveBeenCalledOnce();
  });

  it('never opens in an incognito window', async () => {
    const { api, windows, recheck } = setup();
    windows.forEach((w) => (w.focused = w.incognito));
    await openTabs(api, { urls: ['https://n.example/'] }, { recheck });
    expect(api.create).toHaveBeenCalledWith(expect.objectContaining({ windowId: 1 }));
    await expect(
      openTabs(api, { urls: ['https://n.example/'], windowId: 3 }, { recheck }),
    ).rejects.toMatchObject({ code: 'not_found' });
  });

  it('opens a normal window when only incognito ones are left', async () => {
    const { api, recheck } = setup();
    api.normalWindows.mockResolvedValue([{ id: 3, focused: true, incognito: true }]);
    await openTabs(api, { urls: ['https://n.example/'] }, { recheck });
    expect(api.createWindow).toHaveBeenCalledWith(['https://n.example/'], false);
    expect(api.create).not.toHaveBeenCalled();
  });

  it('reports a tab that could not open and opens the rest', async () => {
    const { api, recheck } = setup();
    api.create.mockRejectedValueOnce(new Error('no'));
    const { tabs, failed } = await openTabs(
      api,
      { urls: ['https://1.example/', 'https://2.example/'] },
      { recheck },
    );
    expect(failed).toEqual([{ url: 'https://1.example/', message: 'no' }]);
    expect(tabs).toHaveLength(1);
  });
});

describe('losing access partway', () => {
  const lockAfter = (calls: number) => {
    const recheck = vi.fn(async () => {
      if (recheck.mock.calls.length > calls) {
        throw new Error('locked');
      }
    });
    return { recheck };
  };
  const urls = ['https://1.example/', 'https://2.example/', 'https://3.example/'];

  it('stops opening and says what did open', async () => {
    const { api } = setup();
    const { tabs, failed } = await openTabs(api, { urls }, lockAfter(1));
    expect(tabs).toMatchObject([{ url: urls[0] }]);
    expect(failed).toEqual(urls.slice(1).map((url) => ({ url, message: 'locked' })));
    expect(api.create).toHaveBeenCalledOnce();
    await expect(openTabs(api, { urls }, lockAfter(0))).rejects.toThrow('locked');
  });

  it('stops moving and grouping', async () => {
    const { api } = setup();
    await expect(moveTabs(api, { tabIds: [11, 12], index: 3 }, lockAfter(1))).rejects.toThrow(
      'locked',
    );
    expect(api.move).toHaveBeenCalledOnce();
    await expect(groupTabs(api, { tabIds: [20], title: 'x' }, lockAfter(1))).rejects.toThrow(
      'locked',
    );
    expect(api.updateGroup).not.toHaveBeenCalled();
  });
});

describe('moving tabs', () => {
  it.each([
    [{ tabIds: [11, 12], index: 2 }, [10, 13, 11, 12]],
    [{ tabIds: [13, 11], index: 1 }, [10, 13, 11, 12]],
    [{ tabIds: [12, 11], windowId: 1 }, [10, 13, 12, 11]],
    [{ tabIds: [11], index: 99 }, [10, 12, 13, 11]],
    [{ tabIds: [13], index: 0 }, [10, 13, 11, 12]],
    [{ tabIds: [20, 13], windowId: 1, index: 1 }, [10, 20, 13, 11, 12]],
  ])('%j keeps the given order', async (args, order) => {
    const fake = setup();
    const { tabs } = await moveTabs(fake.api, args, fake);
    expect(fake.order(1)).toEqual(order);
    expect(tabs.map((t) => t.id)).toEqual(args.tabIds);
  });

  it('refuses moves that would unpin a tab or put one before pinned tabs', async () => {
    const fake = setup();
    await expect(moveTabs(fake.api, { tabIds: [11, 10], index: 0 }, fake)).rejects.toThrow(
      'separately',
    );
    await expect(moveTabs(fake.api, { tabIds: [10], windowId: 2 }, fake)).rejects.toThrow('unpin');
    expect(fake.api.move).not.toHaveBeenCalled();
  });

  it('stops at a tab pinned while access was checked', async () => {
    const fake = setup();
    fake.recheck.mockImplementation(async () => void (fake.find(20).pinned = true));
    await expect(
      moveTabs(fake.api, { tabIds: [20], windowId: 1, index: 0 }, fake),
    ).rejects.toMatchObject({ code: 'conflict' });
    expect(fake.api.move).not.toHaveBeenCalled();
  });

  it('refuses incognito tabs, repeats, and unclear destinations', async () => {
    const fake = setup();
    const move = (args: Parameters<typeof moveTabs>[1]) => moveTabs(fake.api, args, fake);
    await expect(move({ tabIds: [30], windowId: 1 })).rejects.toMatchObject({ code: 'not_found' });
    await expect(move({ tabIds: [11], windowId: 3 })).rejects.toMatchObject({ code: 'not_found' });
    await expect(move({ tabIds: [11, 11], index: 0 })).rejects.toThrow('more than once');
    await expect(move({ tabIds: [11] })).rejects.toThrow('give windowId, index, or both');
    await expect(move({ tabIds: [11, 20], index: 0 })).rejects.toThrow('different windows');
    expect(fake.api.move).not.toHaveBeenCalled();
  });
});

describe('grouping tabs', () => {
  it.each([
    ['pinned', { pinned: true }, 'unpin tabs 11'],
    ['moved to another window', { windowId: 2 }, 'one window'],
  ])('sees a tab %s while access was checked', async (_, change, message) => {
    const fake = setup();
    fake.recheck.mockImplementation(async () => void Object.assign(fake.find(11), change));
    await expect(groupTabs(fake.api, { tabIds: [12, 11] }, fake)).rejects.toThrow(message);
    expect(fake.api.group).not.toHaveBeenCalled();
  });

  it('makes a named group in the window its tabs are in', async () => {
    const fake = setup();
    const { group, tabs } = await groupTabs(
      fake.api,
      { tabIds: [20], title: 'Work', color: 'red' },
      fake,
    );
    expect(fake.api.group).toHaveBeenCalledWith([20], { windowId: 2 });
    expect(group).toMatchObject({ windowId: 2, title: 'Work', color: 'red' });
    expect(tabs).toMatchObject([{ id: 20, groupId: group.id }]);
  });

  it('adds to a group, but not across windows or by unpinning', async () => {
    const fake = setup();
    const group = (args: Parameters<typeof groupTabs>[1]) => groupTabs(fake.api, args, fake);
    expect(await group({ tabIds: [11], groupId: 50 })).toMatchObject({ group: { title: 'Docs' } });
    await expect(group({ tabIds: [20], groupId: 50 })).rejects.toThrow('one window');
    await expect(group({ tabIds: [11, 20] })).rejects.toThrow('one window');
    await expect(group({ tabIds: [10] })).rejects.toThrow('unpin tabs 10');
    await expect(group({ tabIds: [11], groupId: 50, title: 'x' })).rejects.toThrow('new group');
    await expect(group({ tabIds: [11], groupId: 7 })).rejects.toMatchObject({ code: 'not_found' });
    expect(fake.api.group).toHaveBeenCalledOnce();
  });
});

describe('closing tabs', () => {
  it('returns what it closed, so it can be reopened', async () => {
    const fake = setup();
    expect(await closeTabs(fake.api, { tabs: [A, { id: 13 }] }, fake)).toEqual({
      closed: [
        expect.objectContaining({ ...A, title: 'Title 11', index: 1 }),
        expect.objectContaining({ id: 13, scheme: 'file' }),
      ],
      stillOpen: [],
    });
    expect(fake.order(1)).toEqual([10, 12]);
  });

  it.each([
    ['another page', { id: 11, url: 'https://a.example/' }],
    ['a tab that is gone', { id: 77, url: 'https://a.example/' }],
    ['an incognito tab', { id: 30, url: 'https://private.example/' }],
    ['a web page with no url given', { id: 11 }],
    ['a url for a page that is not a web page', { id: 13, url: 'https://a.example/' }],
  ])('closes nothing when one is %s', async (_, tab) => {
    const fake = setup();
    await expect(closeTabs(fake.api, { tabs: [B, tab] }, fake)).rejects.toMatchObject({
      code: 'conflict',
      message: `tabs ${tab.id} are gone or show another page, so nothing was closed; list the tabs again`,
    });
    expect(fake.api.remove).not.toHaveBeenCalled();
  });

  it('closes nothing when a page changed after its card was shown', async () => {
    const fake = setup();
    const args = { tabs: [{ id: 13 }] };
    const approved = closeApproval(await Tabs.read(fake.api), args);
    fake.find(13).url = 'file:///home/me/other.txt';
    await expect(closeTabs(fake.api, args, fake, approved)).rejects.toMatchObject({
      code: 'conflict',
    });
    fake.find(13).url = 'file:///home/me/secret.txt';
    expect(await closeTabs(fake.api, args, fake, approved)).toMatchObject({ stillOpen: [] });
  });

  it('keeps the last normal window, whatever else is open', async () => {
    const fake = setup();
    const c = { id: 20, url: 'https://c.example/' };
    await closeTabs(fake.api, { tabs: [c] }, fake);
    fake.api.remove.mockClear();
    const all = [{ id: 10, url: 'https://mail.example/' }, A, B, { id: 13 }];
    await expect(closeTabs(fake.api, { tabs: all }, fake)).rejects.toThrow('last window');
    expect(fake.api.remove).not.toHaveBeenCalled();
  });

  it('keeps a window when two closes run at once', async () => {
    const fake = setup();
    const all = [{ id: 10, url: 'https://mail.example/' }, A, B, { id: 13 }];
    const results = await Promise.allSettled([
      closeTabs(fake.api, { tabs: all }, fake),
      closeTabs(fake.api, { tabs: [{ id: 20, url: 'https://c.example/' }] }, fake),
    ]);
    expect(results.map((r) => r.status).sort()).toEqual(['fulfilled', 'rejected']);
    expect(fake.windows.some((w) => !w.incognito)).toBe(true);
  });

  it('closes nothing more when an overlapping close got there first', async () => {
    const fake = setup();
    const [first, second] = await Promise.allSettled([
      closeTabs(fake.api, { tabs: [A] }, fake),
      closeTabs(fake.api, { tabs: [A, B] }, fake),
    ]);
    expect(first).toMatchObject({ status: 'fulfilled' });
    expect(second).toMatchObject({ status: 'rejected', reason: { code: 'conflict' } });
    expect(fake.order(1)).toEqual([10, 12, 13]);
  });

  it('can ask again to close a tab the user kept', async () => {
    const fake = setup();
    fake.find(12).holdsOpen = true;
    await closeTabs(fake.api, { tabs: [B] }, fake, undefined, 5);
    fake.find(12).holdsOpen = false;
    expect(await closeTabs(fake.api, { tabs: [B] }, fake)).toMatchObject({ stillOpen: [] });
  });

  it('counts a tab still asking to stay as one that may close', async () => {
    const fake = setup();
    fake.find(20).holdsOpen = true;
    const c = { id: 20, url: 'https://c.example/' };
    expect(await closeTabs(fake.api, { tabs: [c] }, fake, undefined, 5)).toMatchObject({
      stillOpen: [20],
    });
    const all = [{ id: 10, url: 'https://mail.example/' }, A, B, { id: 13 }];
    await expect(closeTabs(fake.api, { tabs: all }, fake)).rejects.toThrow('last window');
  });

  it('sees a page change while access was checked', async () => {
    const fake = setup();
    fake.recheck.mockImplementation(async () => {
      fake.find(11).url = 'https://changed.example/';
    });
    await expect(closeTabs(fake.api, { tabs: [B, A] }, fake)).rejects.toMatchObject({
      code: 'conflict',
    });
    expect(fake.api.remove).not.toHaveBeenCalled();
  });

  it('does not close on an approval whose card said nothing would close', async () => {
    const fake = setup();
    const c = { tabs: [{ id: 20, url: 'https://c.example/' }] };
    const [other] = fake.windows.splice(0, 1);
    const approval = closeApproval(await Tabs.read(fake.api), c);
    fake.windows.unshift(other!);
    await expect(closeTabs(fake.api, c, fake, approval)).rejects.toThrow('last window');
    expect(await closeTabs(fake.api, c, fake)).toMatchObject({ closed: [{ id: 20 }] });
  });

  it('does not wait on a page that asks before leaving', async () => {
    const fake = setup();
    fake.find(12).holdsOpen = true;
    expect(await closeTabs(fake.api, { tabs: [B, A] }, fake, undefined, 5)).toMatchObject({
      closed: [{ id: 11 }],
      stillOpen: [12],
    });
  });

  it('closes nothing once access is gone', async () => {
    const fake = setup();
    fake.recheck.mockRejectedValue(new Error('locked'));
    await expect(closeTabs(fake.api, { tabs: [A] }, fake)).rejects.toThrow('locked');
    expect(fake.api.remove).not.toHaveBeenCalled();
  });
});
