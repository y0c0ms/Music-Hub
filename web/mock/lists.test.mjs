/**
 * Tests for the Library tabs' lists and for the shared star state.
 *
 * Each one is a thing a user ran into on 2026-12-23: a tab that said "No artists
 * yet" for a library full of them, a star or a playlist that never showed up on
 * the tab that lists it, and albums sorted by the button pressed before last.
 *
 * Run: node mock/lists.test.mjs
 */
import assert from 'node:assert/strict';
import { get } from 'svelte/store';
import { createLists } from '../src/lib/lists.js';
import { onChange, noteStarsChanged, starsChanged } from '../src/lib/library-events.js';
import { isStarred, markStarred, starOverrides } from '../src/lib/track.js';
import { artistCounts, plural } from '../src/lib/format.js';

let passed = 0;
async function test(name, fn) {
  try {
    await fn();
    passed++;
    console.log(`  PASS  ${name}`);
  } catch (err) {
    console.error(`  FAIL  ${name}\n        ${err.message}`);
    process.exitCode = 1;
  }
}

/** A fetcher whose answers are released by hand, to put them in any order. */
function manual() {
  const calls = [];
  const fetcher = () => new Promise((resolve, reject) => calls.push({ resolve, reject }));
  return { fetcher, calls };
}
const settle = () => new Promise((r) => setTimeout(r, 0));

await test('a tab opened while another is loading loads too', async () => {
  const slow = manual();
  const lists = createLists({ playlists: slow.fetcher, artists: async () => [{ id: 'a' }] });
  lists.ensure('playlists');
  await lists.ensure('artists');
  assert.deepEqual(get(lists).artists.data, [{ id: 'a' }]);
  assert.equal(get(lists).playlists.loading, true);
});

await test('opening a tab twice fetches once', async () => {
  let n = 0;
  const lists = createLists({ books: async () => (n += 1, []) });
  await Promise.all([lists.ensure('books'), lists.ensure('books')]);
  await lists.ensure('books');
  assert.equal(n, 1);
});

await test('the last sort chosen wins, whatever order the answers arrive in', async () => {
  const { fetcher, calls } = manual();
  const lists = createLists({ albums: fetcher });
  lists.load('albums');
  lists.load('albums');
  calls[1].resolve(['second']);
  await settle();
  calls[0].resolve(['first']);
  await settle();
  assert.deepEqual(get(lists).albums.data, ['second']);
  assert.equal(get(lists).albums.loading, false);
});

await test('a change refreshes the list on screen in place and refetches the others later', async () => {
  let n = 0;
  const lists = createLists({ starred: async () => ++n, playlists: async () => ++n });
  await lists.ensure('starred');
  await lists.ensure('playlists');
  lists.invalidate(['starred', 'playlists'], 'starred');
  assert.equal(get(lists).starred.data, 1, 'the list on screen must not blank');
  assert.equal(get(lists).playlists.data, null);
  await settle();
  assert.equal(get(lists).starred.data, 3);
  await lists.ensure('playlists');
  assert.equal(get(lists).playlists.data, 4);
});

await test('an answer from before a change is not kept', async () => {
  const { fetcher, calls } = manual();
  const lists = createLists({ playlists: fetcher, artists: async () => [] });
  lists.ensure('playlists');
  lists.invalidate(['playlists'], 'artists');
  calls[0].resolve(['old']);
  await settle();
  assert.equal(get(lists).playlists.data, null);
});

await test('a failed first load reports; a failed refresh keeps the rows', async () => {
  let fail = true;
  const lists = createLists({
    books: async () => {
      if (fail) throw new Error('down');
      return ['b'];
    },
  });
  await lists.ensure('books');
  assert.equal(get(lists).books.error, 'down');
  fail = false;
  await lists.load('books');
  fail = true;
  await lists.load('books', { quiet: true });
  assert.deepEqual(get(lists).books, { data: ['b'], loading: false, error: null });
});

await test('another page is appended without repeating a row, and dropped after a reload', async () => {
  const lists = createLists({ albums: async () => [{ id: 1 }, { id: 2 }] });
  await lists.ensure('albums');
  await lists.append('albums', async (rows) => {
    assert.equal(rows.length, 2);
    return [{ id: 2 }, { id: 3 }];
  });
  assert.deepEqual(get(lists).albums.data.map((a) => a.id), [1, 2, 3]);

  let release;
  const page = lists.append('albums', () => new Promise((r) => (release = r)));
  await lists.load('albums');
  release([{ id: 9 }]);
  assert.equal(await page, null);
  assert.deepEqual(get(lists).albums.data.map((a) => a.id), [1, 2]);
});

await test('a change is announced once per change, never on subscribing', () => {
  let n = 0;
  const off = onChange(starsChanged, () => (n += 1));
  assert.equal(n, 0);
  noteStarsChanged();
  noteStarsChanged();
  assert.equal(n, 2);
  off();
  noteStarsChanged();
  assert.equal(n, 2);
});

await test('a star set in one list shows in every copy of the song', () => {
  const fromHome = { id: 'x', starred: false };
  const fromSearch = { id: 'x', starred: false };
  markStarred('x', true);
  assert.equal(isStarred(fromHome, get(starOverrides)), true);
  assert.equal(isStarred(fromSearch, get(starOverrides)), true);
  assert.equal(isStarred({ id: 'y', starred: true }, get(starOverrides)), true);
  assert.equal(isStarred(null, get(starOverrides)), false);
});

await test('an artist with only loose songs is not called "0 albums"', () => {
  assert.equal(artistCounts({ albumCount: 0, songCount: 3 }), '3 songs');
  assert.equal(artistCounts({ albumCount: 1, songCount: 12 }), '1 album · 12 songs');
  assert.equal(artistCounts({ albumCount: 0, songCount: 1 }), '1 song');
  assert.equal(plural(3, 'song', 'songs'), '3 songs');
});

console.log(`\n${passed} passed`);
