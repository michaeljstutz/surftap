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
});
