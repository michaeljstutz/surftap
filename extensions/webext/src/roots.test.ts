import { describe, expect, it } from 'vite-plus/test';
import { describeRoots, type RootNode } from './roots';

const top = (children: RootNode[]): RootNode[] => [{ id: '0', title: '', children }];

describe('describeRoots', () => {
  it('maps Chromium roots by folderType, not ID or title', () => {
    const { roots, warnings } = describeRoots(
      top([
        { id: '1', title: 'Lesezeichenleiste', folderType: 'bookmarks-bar', syncing: false },
        { id: '2', title: 'Weitere', folderType: 'other', syncing: false },
        { id: '3', title: 'Mobil', folderType: 'mobile', syncing: false },
        {
          id: '9',
          title: 'Company',
          folderType: 'managed',
          syncing: false,
          unmodifiable: 'managed',
        },
      ]),
    );
    expect(warnings).toEqual([]);
    expect(roots.map((r) => [r.path, r.role, r.storage, r.readOnly])).toEqual([
      ['/bar', 'bar', 'local', false],
      ['/other', 'other', 'local', false],
      ['/mobile', 'mobile', 'local', false],
      ['/managed', 'managed', undefined, true],
    ]);
    expect(roots[0]).toMatchObject({
      id: '1',
      title: 'Lesezeichenleiste',
      folderType: 'bookmarks-bar',
      syncing: false,
    });
  });

  it('qualifies account and local folders of one role', () => {
    const { roots, warnings } = describeRoots(
      top([
        { id: '1', title: 'Bookmarks bar', folderType: 'bookmarks-bar', syncing: false },
        { id: '4', title: 'Bookmarks bar', folderType: 'bookmarks-bar', syncing: true },
        { id: '2', title: 'Other', folderType: 'other', syncing: true },
      ]),
    );
    expect(warnings).toEqual([]);
    expect(roots.map((r) => r.path)).toEqual(['/bar.local', '/bar.account', '/other']);
  });

  it('uses IDs and warns when one role has two roots of the same storage', () => {
    const { roots, warnings } = describeRoots(
      top([
        { id: '1', title: 'A', folderType: 'other', syncing: false },
        { id: '5', title: 'B', folderType: 'other', syncing: false },
      ]),
    );
    expect(roots.map((r) => r.path)).toEqual(['/other.x-1', '/other.x-5']);
    expect(warnings).toEqual(['2 other roots share a storage type; their paths use IDs']);
  });

  it('maps Firefox root GUIDs and lists unknown roots read-only', () => {
    const { roots, warnings } = describeRoots([
      {
        id: 'root________',
        title: '',
        children: [
          { id: 'menu________', title: 'Bookmarks Menu' },
          { id: 'toolbar_____', title: 'Bookmarks Toolbar' },
          { id: 'unfiled_____', title: 'Other Bookmarks' },
          { id: 'mobile______', title: 'Mobile Bookmarks' },
          { id: 'tags________', title: 'Tags' },
        ],
      },
    ]);
    expect(roots.map((r) => [r.path, r.role, r.readOnly])).toEqual([
      ['/menu', 'menu', false],
      ['/bar', 'bar', false],
      ['/other', 'other', false],
      ['/mobile', 'mobile', false],
      ['/x-tags________', undefined, true],
    ]);
    expect(roots[0]!.storage).toBeUndefined();
    expect(warnings).toEqual(['unknown root "Tags" (tags________) is read-only']);
  });

  it('treats an unrecognized folderType as unknown', () => {
    const { roots } = describeRoots(top([{ id: '7', title: 'New', folderType: 'future' }]));
    expect(roots[0]).toMatchObject({ path: '/x-7', readOnly: true, folderType: 'future' });
    expect(roots[0]!.role).toBeUndefined();
  });

  it("applies the user's overrides within the browser's limits", () => {
    const { roots, warnings } = describeRoots(
      top([
        {
          id: '1',
          title: 'Bar',
          folderType: 'bookmarks-bar',
          override: { id: '1', readOnly: true },
        },
        { id: '2', title: 'Other', folderType: 'other', override: { id: '2', hidden: true } },
        { id: '7', title: 'Vendor', folderType: 'vendor', override: { id: '7', role: 'bar' } },
        {
          id: '9',
          title: 'Company',
          folderType: 'managed',
          unmodifiable: 'managed',
          override: { id: '9', role: 'other' },
        },
        {
          id: '8',
          title: 'Locked',
          folderType: 'x',
          unmodifiable: 'x',
          override: { id: '8', role: 'menu' },
        },
      ]),
    );
    expect(roots.map((r) => [r.id, r.path, r.role, r.readOnly, r.hidden])).toEqual([
      ['1', '/bar.x-1', 'bar', true, undefined],
      ['2', '/other.x-2', 'other', false, true],
      ['7', '/bar.x-7', 'bar', false, undefined],
      ['9', '/other.x-9', 'other', true, undefined],
      ['8', '/menu', 'menu', true, undefined],
    ]);
    expect(warnings).toEqual(
      expect.arrayContaining([
        'root "Bar" (1) is overridden: read-only',
        'root "Other" (2) is overridden: hidden',
        'root "Vendor" (7) is overridden: role bar',
      ]),
    );
    expect(warnings.some((w) => w.startsWith('unknown root'))).toBe(false);
  });

  it('keeps managed bookmarks read-only under another role', () => {
    const { roots } = describeRoots(
      top([
        { id: '9', title: 'Company', folderType: 'managed', override: { id: '9', role: 'bar' } },
      ]),
    );
    expect(roots[0]).toMatchObject({ path: '/bar', role: 'bar', readOnly: true });
  });
});
