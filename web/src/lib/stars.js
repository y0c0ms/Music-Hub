import { get } from 'svelte/store';
import * as api from './api.js';
import { isStarred, markStarred, starOverrides } from './track.js';
import { noteStarsChanged } from './library-events.js';
import { toast } from './toast.js';

/**
 * Flip a song's star everywhere it is on screen, then save it.
 *
 * Shown at once and put back if the server refuses, so the star never claims
 * something that was not stored.
 */
export async function toggleStar(track) {
  const want = !isStarred(track, get(starOverrides));
  markStarred(track.id, want);
  try {
    await (want ? api.star(track.id) : api.unstar(track.id));
    noteStarsChanged();
  } catch (err) {
    markStarred(track.id, !want);
    toast(err.message || 'Could not update favourite', 'error');
  }
}
