import { describe, expect, it } from 'vite-plus/test';
import { closeCard, groupCard, moveCard, openCard, plainText } from './tab-cards';
import { Tabs } from './tabs';
import { fakeTabs } from './testing/fake-tabs';

const read = (fake = fakeTabs()) => Tabs.read(fake.api);
const C = { id: 20, url: 'https://c.example/' };

describe('tab approval cards', () => {
  it('show every URL to open in full, with its real site', async () => {
    const long = `https://a.example/?d=${'x'.repeat(500)}`;
    const card = openCard(await read(), { urls: [long, 'https://аpple.example/'], windowId: 2 });
    expect(card.summary).toBe('Open 2 tabs');
    expect(card.tabs[0]).toEqual({ site: 'https://a.example', url: long, marks: [] });
    expect(card.tabs[1]!.site).toMatch(/^https:\/\/xn--/);
    expect(card.notes[0]).toBe('Opens in the window showing https://c.example.');
  });

  it('show what a close removes, including pages agents cannot see', async () => {
    const card = closeCard(await read(), {
      tabs: [C, { id: 13 }, { id: 10, url: 'https://mail.example/' }],
    });
    expect(card.tabs).toMatchObject([
      { site: 'https://c.example', title: 'Title 20', marks: [] },
      { url: 'file:///home/me/secret.txt' },
      { marks: ['pinned'] },
    ]);
    expect(card.notes).toEqual([
      'Closes 1 whole window.',
      'You can reopen these from recently closed tabs, but may lose what you typed in them.',
    ]);
  });

  it('mark changed and missing tabs instead of failing', async () => {
    const card = closeCard(await read(), {
      tabs: [
        { id: 11, url: 'https://guess.example/' },
        { id: 30, url: 'https://private.example/' },
      ],
    });
    expect(card.tabs).toEqual([
      expect.objectContaining({
        site: 'https://a.example',
        marks: ['changed'],
      }),
      { url: 'tab 30', marks: ['no longer open'] },
    ]);
    expect(card.notes).toEqual([
      'Some tabs changed or closed since the agent looked, so nothing will close.',
    ]);
  });

  it('say when a close would be refused for the last window', async () => {
    const fake = fakeTabs();
    fake.windows.splice(0, 1);
    expect(closeCard(await read(fake), { tabs: [C] }).notes).toEqual([
      'This could close your last window, so nothing will close.',
    ]);
  });

  it('describe moves and groups', async () => {
    const now = await read();
    expect(moveCard(now, { tabIds: [20], windowId: 1, index: 0 }).notes).toEqual([
      'Moves to the window showing https://a.example.',
      'Closes 1 whole window.',
      'Goes to position 1.',
    ]);
    expect(moveCard(now, { tabIds: [20], windowId: 3 }).notes[0]).toMatch('no longer open');
    expect(groupCard(now, { tabIds: [11], title: 'Work', color: 'red' }).notes).toEqual([
      'Makes a new group "Work" (red).',
    ]);
    expect(groupCard(now, { tabIds: [11], groupId: 50 }).notes).toEqual([
      'Adds to the group "Docs" (blue).',
    ]);
  });

  it('strip characters that reorder or hide text', () => {
    expect(plainText('a\u202eb\u200bc\nd')).toBe('abcd');
  });
});
