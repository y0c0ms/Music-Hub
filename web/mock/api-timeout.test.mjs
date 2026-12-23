/**
 * Tests for the request deadline in lib/api.js — run with
 * `node mock/api-timeout.test.mjs`.
 *
 * The case worth testing is the one a phone hits and a desktop does not: a
 * connection that is accepted and then never answered. `fetch` waits for the OS
 * TCP timeout (minutes), so without a deadline the boot spinner never resolves
 * and the offline screen is unreachable. Reported 2026-11-09.
 */
import assert from 'node:assert/strict';

// --- minimal browser stubs ----------------------------------------------------

globalThis.localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };

const api = await import('../src/lib/api.js');

const realFetch = globalThis.fetch;
const restore = () => {
  globalThis.fetch = realFetch;
};

// --- a link that accepts and never answers ------------------------------------

let aborted = false;
globalThis.fetch = (_path, init) =>
  new Promise((_resolve, reject) => {
    init.signal.addEventListener('abort', () => {
      aborted = true;
      reject(new DOMException('The operation was aborted.', 'AbortError'));
    });
  });

const started = Date.now();
await assert.rejects(
  () => api.me({ timeoutMs: 60 }),
  (err) => {
    assert.equal(err.name, 'ApiError', `expected an ApiError, got ${err.name}`);
    assert.equal(err.status, 0);
    assert.equal(err.code, 'offline');
    return true;
  },
  'a request that is never answered must be abandoned, not waited on',
);
const took = Date.now() - started;
assert.ok(took < 2000, `the deadline must fire at once, took ${took}ms`);
assert.ok(aborted, 'the abandoned request must be aborted so its socket is freed');

// --- a caller's own abort is not a dead link ----------------------------------

globalThis.fetch = (_path, init) =>
  new Promise((_resolve, reject) => {
    init.signal.addEventListener('abort', () =>
      reject(new DOMException('The operation was aborted.', 'AbortError')),
    );
  });
const ctrl = new AbortController();
const pending = api.search('x', ctrl.signal).then(
  () => 'resolved',
  (err) => err.name,
);
ctrl.abort();
assert.equal(
  await pending,
  'AbortError',
  'a search the user typed over must still look like an abort, not an outage',
);

// --- a tap cannot hang either -------------------------------------------------

let commandAborted = false;
globalThis.fetch = (_path, init) =>
  new Promise((_resolve, reject) => {
    init.signal.addEventListener('abort', () => {
      commandAborted = true;
      reject(new DOMException('The operation was aborted.', 'AbortError'));
    });
  });
const cmdStart = Date.now();
await assert.rejects(
  () => api.playbackCommand({ action: 'next', deviceId: 'd', version: 1 }),
  (err) => err.name === 'AbortError',
  'a playback command on a dead link must fail so the retry ladder can run',
);
const cmdTook = Date.now() - cmdStart;
assert.ok(cmdTook < 6000, `the command deadline must be bounded, took ${cmdTook}ms`);
assert.ok(commandAborted, 'the command request must be aborted');

// --- a slow source is not a dead link -----------------------------------------
//
// The first version of the deadline applied to every call alike, and Explore
// answered "Cannot reach the server" every time: the server needs 14s to build a
// deck. Reported 2026-12-23. Each of these waits on YouTube or another source.

const deadlines = [];
const realSetTimeout = globalThis.setTimeout;
globalThis.setTimeout = (fn, ms, ...rest) => {
  deadlines.push(ms);
  return realSetTimeout(fn, ms, ...rest);
};
globalThis.fetch = async () => new Response('[]', { status: 200 });
const rel = { artist: 'a', title: 't', mbid: '' };
for (const [name, call] of Object.entries({
  deck: () => api.deck(),
  newReleases: () => api.newReleases(),
  releaseTracks: () => api.releaseTracks(rel),
  releaseSource: () => api.releaseSource(rel),
  acquireRelease: () => api.acquireRelease(rel),
  acquireSearch: () => api.acquireSearch('x'),
  acquireAlbums: () => api.acquireAlbums('x'),
  albumMissing: () => api.albumMissing('x'),
  booksSearch: () => api.booksSearch('x'),
  booksChapters: () => api.booksChapters({}),
})) {
  deadlines.length = 0;
  await call();
  assert.ok(deadlines[0] >= 60000, `${name} gives up after ${deadlines[0]}ms`);
}
// The library itself still fails fast: it answers in milliseconds or not at all.
deadlines.length = 0;
await api.home();
assert.ok(deadlines[0] <= 10000, `home waits ${deadlines[0]}ms on a dead link`);
globalThis.setTimeout = realSetTimeout;

// --- an ordinary answer is untouched ------------------------------------------

globalThis.fetch = async () => new Response(JSON.stringify({ ok: true }), { status: 200 });
assert.deepEqual(await api.me({ timeoutMs: 60 }), { ok: true });

restore();
console.log('api timeout: 5 PASS');
