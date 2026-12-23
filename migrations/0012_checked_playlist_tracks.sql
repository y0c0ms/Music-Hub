-- The release's track titles, so a warm sweep can still tell that a single is
-- already on an album it lists. Without them the sweep only knew the tracklist
-- on the one night a playlist was resolved. An empty array means "not recorded":
-- such a row is resolved once more and then cached like any other.
ALTER TABLE checked_release_playlists
    ADD COLUMN IF NOT EXISTS tracks text[] NOT NULL DEFAULT '{}';
