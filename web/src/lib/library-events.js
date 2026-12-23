import { writable } from 'svelte/store';

/**
 * 'Something the screens show has just changed.'
 *
 * Screens are never destroyed on tab switch — App.svelte toggles visibility so
 * each tab keeps its scroll position and in-flight requests. That is good for
 * the player and fatal for freshness: a screen fetches once per session, so a
 * track downloaded in Search, a song starred on Home or a playlist made from a
 * song's sheet does not show up elsewhere until the app is restarted. Navigating
 * to the tab is NOT enough, which is the part that looks like a bug to whoever is
 * holding the phone.
 *
 * Counters rather than booleans, so two changes in a row are two events and
 * `$libraryChanged` is always a fresh value for a reactive statement to fire on.
 */

/** The set of songs on disk: a download was indexed, or a file was deleted. */
export const libraryChanged = writable(0);
export const noteLibraryChanged = () => libraryChanged.update((n) => n + 1);

/** A playlist was created, renamed, deleted or given a song. */
export const playlistsChanged = writable(0);
export const notePlaylistsChanged = () => playlistsChanged.update((n) => n + 1);

/** A song was starred or unstarred. */
export const starsChanged = writable(0);
export const noteStarsChanged = () => starsChanged.update((n) => n + 1);

/** Run `fn` on every change after now, skipping the store's initial value. */
export function onChange(store, fn) {
  let first = true;
  return store.subscribe(() => {
    if (first) first = false;
    else fn();
  });
}
