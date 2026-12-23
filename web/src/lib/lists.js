import { writable, get } from 'svelte/store';

/**
 * The lists behind the Library tabs: fetched once, kept, and refetched when
 * something they show has changed.
 *
 * The Library screen is hidden rather than unmounted on a tab switch, so whatever
 * it holds stays on screen for the whole session. That made three things go
 * wrong, and this module exists so each has one answer with a test:
 *
 *   - One `loading` flag was shared by five lists. Tapping Artists while Playlists
 *     was still loading did nothing at all, and Artists then said "No artists
 *     yet" for good.
 *   - Only albums and books were refetched after a change. A song starred on Home
 *     never reached Starred, and a playlist made from a song's sheet never
 *     reached Playlists.
 *   - A slow answer could overwrite a newer one: change the album sort twice
 *     quickly and the first sort could win.
 *
 * @param {Record<string, () => Promise<any>>} fetchers one per list
 */
export function createLists(fetchers) {
  const empty = () => ({ data: null, loading: false, error: null });
  const store = writable(
    Object.fromEntries(Object.keys(fetchers).map((key) => [key, empty()])),
  );
  // The newest request per list. Only its answer may be written.
  const newest = {};

  const patch = (key, change) => store.update((all) => ({ ...all, [key]: { ...all[key], ...change } }));

  /** Fetch now. `quiet` keeps the current rows on screen while it runs. */
  async function load(key, { quiet = false } = {}) {
    const mine = (newest[key] = (newest[key] || 0) + 1);
    const keep = quiet && get(store)[key].data !== null;
    patch(key, keep ? { error: null } : { data: null, loading: true, error: null });
    try {
      const data = await fetchers[key]();
      if (mine === newest[key]) patch(key, { data, loading: false });
    } catch (err) {
      if (mine !== newest[key]) return;
      // A failed background refresh leaves a working list alone.
      patch(key, keep ? {} : { loading: false, error: err?.message || 'Could not load your library' });
    }
  }

  return {
    subscribe: store.subscribe,
    load,

    /** Fetch unless it is already here or on its way. */
    ensure(key) {
      const { data, loading } = get(store)[key];
      if (data === null && !loading) return load(key);
      return Promise.resolve();
    },

    /**
     * These lists no longer match the server. The one on screen refreshes in
     * place; the others are dropped and fetched when their tab is next opened.
     */
    invalidate(keys, onScreen) {
      for (const key of keys) {
        if (key === onScreen) {
          load(key, { quiet: true });
        } else {
          newest[key] = (newest[key] || 0) + 1; // an answer in flight is stale too
          patch(key, empty());
        }
      }
    },

    /** Append a page, unless the list was reloaded while the page was fetched. */
    async append(key, fetchPage) {
      const seen = newest[key];
      const page = await fetchPage(get(store)[key].data || []);
      if (seen !== newest[key]) return null;
      const known = new Set((get(store)[key].data || []).map((row) => row.id));
      patch(key, {
        data: [...(get(store)[key].data || []), ...page.filter((row) => !known.has(row.id))],
      });
      return page;
    },
  };
}
