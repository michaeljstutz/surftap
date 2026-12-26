import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vite-plus/test';
import { Bookmarks, escapeTitle, parsePath, type TreeNode } from './bookmarks';
import { InvalidArgs } from './errors';

function folder(
  id: string,
  parentId: string,
  index: number,
  title: string,
  children: TreeNode[] = [],
): TreeNode {
  return { id, parentId, index, title, children };
}
function bookmark(
  id: string,
  parentId: string,
  index: number,
  title: string,
  url: string,
): TreeNode {
  return { id, parentId, index, title, url, dateAdded: 0 };
}

// Account and local bars, plus "other" with duplicate and awkward titles.
const tree: TreeNode[] = [
  {
    id: '0',
    title: '',
    children: [
      {
        ...folder('1', '0', 0, 'Bookmarks bar', [
          folder('10', '1', 0, 'Dev', [
            bookmark('100', '10', 0, 'Rust Book', 'https://doc.rust-lang.org/book/'),
            folder('101', '10', 1, 'Tools', [
              bookmark('1010', '101', 0, 'Crates', 'https://crates.io/'),
            ]),
          ]),
          bookmark('11', '1', 1, 'News', 'https://news.example.com/'),
        ]),
        folderType: 'bookmarks-bar',
        syncing: true,
      },
      {
        ...folder('2', '0', 1, 'Bookmarks bar', [folder('20', '2', 0, 'Local', [])]),
        folderType: 'bookmarks-bar',
        syncing: false,
      },
      {
        ...folder('3', '0', 2, 'Other bookmarks', [
          folder('30', '3', 0, 'Twin', []),
          folder('31', '3', 1, 'Twin', []),
          folder('32', '3', 2, 'a/b\\c', [bookmark('320', '32', 0, '', 'https://rust-lang.org/')]),
          bookmark('33', '3', 3, 'Rust home', 'https://www.rust-lang.org/'),
          bookmark('34', '3', 4, 'Rust again', 'https://www.rust-lang.org/'),
        ]),
        folderType: 'other',
        syncing: false,
      },
    ],
  },
];

const bookmarks = new Bookmarks(tree);

function error(fn: () => unknown): { code: string; message: string } {
  try {
    fn();
  } catch (e) {
    return e as { code: string; message: string };
  }
  throw new Error('expected an error');
}

describe('paths', () => {
  it('escape and parse titles', () => {
    expect(escapeTitle('a/b\\c')).toBe('a\\/b\\\\c');
    expect(escapeTitle('')).toBe('""');
    expect(parsePath('/other/a\\/b\\\\c/""')).toEqual(['other', 'a/b\\c', '']);
    for (const bad of ['other', '/other/', '//x', '/a\\b']) {
      expect(() => parsePath(bad), bad).toThrow(InvalidArgs);
    }
  });

  it('label nodes from their root', () => {
    const { nodes } = bookmarks.get({ ids: ['1010', '20', '320'] });
    expect(nodes.map((n) => n.path)).toEqual([
      '/bar.account/Dev/Tools/Crates',
      '/bar.local/Local',
      '/other/a\\/b\\\\c/""',
    ]);
  });
});

describe('getTree', () => {
  it('returns every root with storage and role', () => {
    const { nodes } = bookmarks.getTree({ maxDepth: 0 });
    expect(nodes).toEqual([
      expect.objectContaining({
        id: '1',
        path: '/bar.account',
        role: 'bar',
        storage: 'account',
        childCount: 2,
      }),
      expect.objectContaining({
        id: '2',
        path: '/bar.local',
        role: 'bar',
        storage: 'local',
        childCount: 1,
      }),
      expect.objectContaining({
        id: '3',
        path: '/other',
        role: 'other',
        storage: 'local',
        childCount: 5,
      }),
    ]);
    expect(nodes[0]!.children).toBeUndefined();
  });

  it('starts at a folder by ID or path and limits depth', () => {
    const byPath = bookmarks.getTree({ path: '/bar.account/Dev', maxDepth: 1 });
    expect(byPath).toEqual(bookmarks.getTree({ folderId: '10', maxDepth: 1 }));
    const dev = byPath.nodes[0]!;
    expect(dev.children!.map((n) => n.id)).toEqual(['100', '101']);
    expect(dev.children![1]).toMatchObject({ childCount: 1 });
    expect(dev.children![1]!.children).toBeUndefined();
  });

  it('can leave out bookmarks while keeping child counts', () => {
    const dev = bookmarks.getTree({ folderId: '10', includeBookmarks: false }).nodes[0]!;
    expect(dev.childCount).toBe(2);
    expect(dev.children!.map((n) => n.id)).toEqual(['101']);
    expect(dev.children![0]!.children).toEqual([]);
  });

  it('rejects conflicting, missing, and non-folder starts', () => {
    expect(error(() => bookmarks.getTree({ folderId: '10', path: '/other' })).code).toBe(
      'invalid_args',
    );
    expect(error(() => bookmarks.getTree({ folderId: 'nope' })).code).toBe('not_found');
    expect(error(() => bookmarks.getTree({ folderId: '0' })).code).toBe('not_found');
    expect(error(() => bookmarks.getTree({ folderId: '11' })).code).toBe('invalid_args');
  });
});

describe('path resolution', () => {
  it('needs a qualified root when account and local roots share a role', () => {
    const err = error(() => bookmarks.getChildren({ path: '/bar/Dev' }));
    expect(err.code).toBe('ambiguous_path');
    expect(err.message).toContain('/bar.account (id 1)');
    expect(err.message).toContain('/bar.local (id 2)');
  });

  it('lists candidate IDs for duplicate sibling folders', () => {
    const err = error(() => bookmarks.getChildren({ path: '/other/Twin' }));
    expect(err.code).toBe('ambiguous_path');
    expect(err.message).toContain('30 or 31');
  });

  it('reports missing roots and folders', () => {
    expect(error(() => bookmarks.getChildren({ path: '/menu' })).message).toContain(
      'roots are /bar.account, /bar.local, /other',
    );
    expect(error(() => bookmarks.getChildren({ path: '/other/Nope' })).code).toBe('not_found');
    // A bookmark is not a folder on the way.
    expect(error(() => bookmarks.getChildren({ path: '/bar.account/News' })).code).toBe(
      'not_found',
    );
  });
});

describe('flat', () => {
  it('lists every node in tree order without children', () => {
    const nodes = bookmarks.flat();
    expect(nodes.length).toBeGreaterThan(3);
    expect(nodes.every((node) => node.children === undefined)).toBe(true);
    expect(nodes[0]!.parentId).toBe('0');
    const ids = nodes.map((node) => node.id);
    for (const node of nodes) {
      if (node.parentId !== '0') {
        expect(ids.indexOf(node.parentId!), node.id).toBeLessThan(ids.indexOf(node.id));
      }
    }
  });
});

describe('getChildren', () => {
  it('lists direct children with counts but no grandchildren', () => {
    const { nodes } = bookmarks.getChildren({ path: '/other/a\\/b\\\\c' });
    expect(nodes).toEqual([
      {
        id: '320',
        parentId: '32',
        index: 0,
        kind: 'bookmark',
        title: '',
        url: 'https://rust-lang.org/',
        path: '/other/a\\/b\\\\c/""',
        dateAdded: '1970-01-01T00:00:00.000Z',
      },
    ]);
    expect(error(() => bookmarks.getChildren({})).code).toBe('invalid_args');
  });
});

describe('get', () => {
  it('names every missing ID', () => {
    expect(error(() => bookmarks.get({ ids: ['10', 'x', 'y'] })).message).toContain('x, y');
  });
});

describe('search', () => {
  it('matches every word in titles and URLs', () => {
    const ids = (r: { nodes?: { id: string }[] }) => r.nodes!.map((n) => n.id);
    expect(ids(bookmarks.search({ query: 'RUST book' }))).toEqual(['100']);
    expect(ids(bookmarks.search({ query: 'rust' }))).toEqual(['100', '320', '33', '34']);
    expect(ids(bookmarks.search({ domain: 'Rust-Lang.org' }))).toEqual(['100', '320', '33', '34']);
    expect(ids(bookmarks.search({ domain: 'lang.org' }))).toEqual([]);
    expect(ids(bookmarks.search({ url: 'https://crates.io/' }))).toEqual(['1010']);
    expect(ids(bookmarks.search({ pathPrefix: '/bar.account/Dev', kind: 'bookmark' }))).toEqual([
      '100',
      '1010',
    ]);
    expect(ids(bookmarks.search({ kind: 'folder', query: 'twin' }))).toEqual(['30', '31']);
  });

  it('limits results and says when it did', () => {
    expect(bookmarks.search({ query: 'rust', limit: 2 })).toMatchObject({ truncated: true });
    expect(bookmarks.search({ query: 'rust', limit: 2 }).nodes).toHaveLength(2);
    expect(bookmarks.search({ query: 'rust', limit: 4 }).truncated).toBe(false);
  });

  it('groups bookmarks that share a URL', () => {
    const result = bookmarks.search({ findDuplicates: true });
    expect(result.nodes).toEqual([]);
    expect(result.duplicates).toEqual([
      {
        url: 'https://www.rust-lang.org/',
        nodes: [expect.objectContaining({ id: '33' }), expect.objectContaining({ id: '34' })],
      },
    ]);
    expect(
      bookmarks.search({ findDuplicates: true, pathPrefix: '/bar.account' }).duplicates,
    ).toEqual([]);
  });
});

describe('bookmark-node fixture', () => {
  it('matches what getTree returns for the same tree', () => {
    const fixture = JSON.parse(
      readFileSync(
        new URL('../../../protocol/fixtures/bookmark-node.json', import.meta.url),
        'utf8',
      ),
    ) as { rootBar: unknown; rootOther: unknown };
    const fixtureTree: TreeNode[] = [
      {
        id: '0',
        title: '',
        children: [
          {
            ...folder('1', '0', 0, 'Bookmarks Bar', [
              folder('42', '1', 0, 'Daily', [
                {
                  ...bookmark('99', '42', 0, 'Example', 'https://example.com/'),
                  dateAdded: Date.parse('2026-12-24T00:00:00Z'),
                },
              ]),
            ]),
            folderType: 'bookmarks-bar',
          },
          {
            ...folder('2', '0', 1, 'Other Bookmarks', [folder('101', '2', 0, 'Research')]),
            folderType: 'other',
          },
        ],
      },
    ];
    expect(new Bookmarks(fixtureTree).getTree({}).nodes).toEqual([
      fixture.rootBar,
      fixture.rootOther,
    ]);
  });
});

describe('quoted titles', () => {
  const quoted = new Bookmarks([
    {
      id: '0',
      title: '',
      children: [
        {
          ...folder('1', '0', 0, 'Other', [
            folder('2', '1', 0, '', [bookmark('20', '2', 0, 'in empty', 'https://a.example/')]),
            folder('3', '1', 1, '""', [bookmark('30', '3', 0, 'in quotes', 'https://b.example/')]),
          ]),
          folderType: 'other',
        },
      ],
    },
  ]);

  it('keep an empty title and a literal "" apart', () => {
    expect(escapeTitle('""')).toBe('\\"\\"');
    expect(parsePath('/other/\\"\\"')).toEqual(['other', '""']);
    const [empty, quotes] = quoted.get({ ids: ['2', '3'] }).nodes;
    expect(empty!.path).toBe('/other/""');
    expect(quotes!.path).toBe('/other/\\"\\"');
    for (const node of [empty!, quotes!]) {
      expect(quoted.getTree({ path: node.path, maxDepth: 0 }).nodes[0]!.id).toBe(node.id);
    }
    expect(quoted.search({ pathPrefix: quotes!.path }).nodes!.map((n) => n.id)).toEqual(['30']);
  });
});

describe('deep trees', () => {
  let node: TreeNode = folder('d42', 'd41', 0, 'Level 42');
  for (let level = 41; level >= 1; level--) {
    node = folder(`d${level}`, `d${level - 1}`, 0, `Level ${level}`, [node]);
  }
  const deep = new Bookmarks([
    { id: '0', title: '', children: [{ ...node, folderType: 'other' }] },
  ]);

  it('only count folders against the limit when bookmarks are left out', () => {
    let tip: TreeNode = folder('e41', 'e40', 0, 'Level 41', [
      bookmark('leaf', 'e41', 0, 'Leaf', 'https://example.com/'),
    ]);
    for (let level = 40; level >= 1; level--) {
      tip = folder(`e${level}`, `e${level - 1}`, 0, `Level ${level}`, [tip]);
    }
    const shallow = new Bookmarks([
      { id: '0', title: '', children: [{ ...tip, folderType: 'other' }] },
    ]);
    expect(error(() => shallow.getTree({})).code).toBe('invalid_args');
    expect(shallow.getTree({ includeBookmarks: false }).nodes[0]!.id).toBe('e1');
  });

  it('refuse to expand past the depth limit unless maxDepth says where to stop', () => {
    expect(error(() => deep.getTree({})).code).toBe('invalid_args');
    expect(deep.getTree({ maxDepth: 40 }).nodes[0]!.childCount).toBe(1);
    expect(deep.getTree({ folderId: 'd2' }).nodes[0]!.id).toBe('d2');
  });
});
