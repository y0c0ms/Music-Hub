//! Turning three overlapping feeds into one list of new releases.
//!
//! `ListenBrainz`, `MusicBrainz` and the artists' `YouTube` channels all describe
//! the same music, each in its own way: the same record arrives twice under two
//! spellings of the artist, and every song an artist put out ahead of an album
//! arrives again as a single. [`consolidate`] is the one place that decides what
//! a listener should see. It does no I/O, so every rule here is tested directly.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::discovery::{norm, same_artist, Release};

/// A release with at most this many known tracks can be a single with B-sides,
/// whatever its source calls it: `YouTube` files a two-track single as an album.
const SINGLE_MAX_TRACKS: usize = 3;

/// A bracketed part of a title: `(feat. X)`, `[Official Video]`, `(Remix)`.
static BRACKETED: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\s*[(\[][^)\]]*[)\]]").ok());

/// An unbracketed credit running to the end of the title: `Song feat. X`.
static TRAILING_CREDIT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)\s+(?:feat\.?|ft\.?|featuring)\s+[^()\[\]]*$").ok());

/// Whether a bracketed part names guests or the upload, not the recording.
///
/// `(Remix)`, `(Ao Vivo)` or `(With X Extended Mix)` is a different recording and
/// must keep its title distinct, so anything not recognised here is kept.
fn is_credit(part: &str) -> bool {
    const RECORDING: &[&str] = &["mix", "version", "versão", "edit", "live", "vivo"];
    const CREDIT: &[&str] = &[
        "feat",
        "ft",
        "featuring",
        "with",
        "prod",
        "official",
        "lyric",
        "lyrics",
        "audio",
        "video",
        "visualizer",
        "visualiser",
        "explicit",
    ];
    let words: Vec<String> = part
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect();
    let first = words.first().map_or("", String::as_str);
    CREDIT.contains(&first)
        && !words
            .iter()
            .any(|w| RECORDING.iter().any(|r| w == r || w.ends_with("mix")))
}

/// A song title reduced to what identifies the song by this artist: no guest
/// credits, no "(Official Video)", no leading "Artist - ", folded by [`norm`].
#[must_use]
pub fn song_key(artist: &str, title: &str) -> String {
    let mut t = title.trim().to_owned();
    if let Some((head, tail)) = t.split_once(" - ") {
        if !tail.trim().is_empty() && same_artist(head, artist) {
            t = tail.trim().to_owned();
        }
    }
    if let Some(re) = BRACKETED.as_ref() {
        t = re
            .replace_all(&t, |c: &regex::Captures<'_>| {
                let part = c.get(0).map_or("", |m| m.as_str());
                if is_credit(part) {
                    String::new()
                } else {
                    part.to_owned()
                }
            })
            .into_owned();
    }
    if let Some(re) = TRAILING_CREDIT.as_ref() {
        t = re.replace(&t, "").into_owned();
    }
    let key = norm(&t);
    // A title that was nothing but a credit keeps its full form: an empty key
    // would equal every other empty key.
    if key.is_empty() {
        norm(title)
    } else {
        key
    }
}

fn is_single(r: &Release) -> bool {
    r.kind.eq_ignore_ascii_case("single")
}

/// Whether every song on `r` is also on `album`, which must be the larger record.
fn is_on_album(r: &Release, album: &Release) -> bool {
    if is_single(album) || !same_artist(&r.artist, &album.artist) {
        return false;
    }
    // Without a tracklist a single is judged by its title, the song it is named for.
    let songs: Vec<String> = if r.tracks.is_empty() {
        if !is_single(r) {
            return false;
        }
        vec![song_key(&r.artist, &r.title)]
    } else if is_single(r) || r.tracks.len() <= SINGLE_MAX_TRACKS {
        r.tracks.iter().map(|t| song_key(&r.artist, t)).collect()
    } else {
        return false;
    };
    let on_album: Vec<String> = album
        .tracks
        .iter()
        .map(|t| song_key(&album.artist, t))
        .collect();
    on_album.len() > songs.len()
        && songs
            .iter()
            .all(|s| !s.is_empty() && on_album.iter().any(|a| a == s))
}

/// Fold a second description of the same release into the one already kept.
///
/// The copy that can be opened and downloaded exactly (it has a tracklist) wins,
/// and an album is never replaced by the single of the same name. A real date
/// beats a playlist's last-edited stamp, whichever copy carried it.
fn merge(kept: &mut Release, other: Release) {
    let better = (is_single(kept) && !is_single(&other))
        || (is_single(kept) == is_single(&other)
            && kept.tracks.is_empty()
            && !other.tracks.is_empty());
    let loser = if better {
        std::mem::replace(kept, other)
    } else {
        other
    };
    if kept.date_uncertain && !loser.date_uncertain && !loser.date.is_empty() {
        kept.date = loser.date;
        kept.date_uncertain = false;
    }
    if kept.cover.is_empty() {
        kept.cover = loser.cover;
    }
    // A dismissal is stored under the id of the copy that was on screen, so the
    // surviving row has to answer to the ids of every copy it stands for.
    kept.other_ids.push(loser.mbid);
    kept.other_ids.extend(loser.other_ids);
}

/// The list a listener should see: one row per release, newest first, and no
/// single whose songs are on an album in the same list.
#[must_use]
pub fn consolidate(mut releases: Vec<Release>) -> Vec<Release> {
    releases.sort_by(release_order);
    let mut out: Vec<Release> = Vec::with_capacity(releases.len());
    for r in releases {
        let key = song_key(&r.artist, &r.title);
        match out
            .iter_mut()
            .find(|k| song_key(&k.artist, &k.title) == key && same_artist(&k.artist, &r.artist))
        {
            Some(kept) => merge(kept, r),
            None => out.push(r),
        }
    }
    let (albums, rest): (Vec<Release>, Vec<Release>) = out
        .into_iter()
        .partition(|r| !is_single(r) && r.tracks.len() > SINGLE_MAX_TRACKS);
    // Short records are compared with the long ones, then with each other.
    let mut list = albums;
    let (short, singles): (Vec<Release>, Vec<Release>) =
        rest.into_iter().partition(|r| !is_single(r));
    for r in short.into_iter().chain(singles) {
        if !list.iter().any(|album| is_on_album(&r, album)) {
            list.push(r);
        }
    }
    list.sort_by(release_order);
    list
}

/// Whether knowing this album's tracklist could hide a single in the list.
///
/// `MusicBrainz` answers one request a second, so a tracklist is only fetched for
/// an album that has none and whose artist also has a single here.
#[must_use]
pub fn needs_tracklist(album: &Release, all: &[Release]) -> bool {
    !is_single(album)
        && album.tracks.is_empty()
        && !album.tracklist_path.is_empty()
        && all
            .iter()
            .any(|r| is_single(r) && same_artist(&r.artist, &album.artist))
}

/// Track titles out of a `MusicBrainz` release lookup, or out of a browse of a
/// release group's editions - then the longest edition, because a song on any
/// edition is on the album.
#[must_use]
pub fn parse_recordings(body: &Value) -> Vec<String> {
    let titles = |release: &Value| -> Vec<String> {
        release["media"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["tracks"].as_array())
            .flatten()
            .filter_map(|t| t["title"].as_str())
            .map(str::to_owned)
            .collect()
    };
    body["releases"].as_array().map_or_else(
        || titles(body),
        |editions| {
            editions
                .iter()
                .map(titles)
                .max_by_key(Vec::len)
                .unwrap_or_default()
        },
    )
}

/// The list's ordering: dated rows first, newest first, then the more confident
/// match.
///
/// It also decides which copy of a release is met first. An uncertain date is the
/// playlist's last-modified stamp, not a release date, so it must lose to a real
/// one: with the comparison reversed, all 175 uncertain rows once sat on top and
/// an undated `YouTube` copy beat a dated `MusicBrainz` copy of the same record.
pub fn release_order(a: &Release, b: &Release) -> std::cmp::Ordering {
    a.date_uncertain
        .cmp(&b.date_uncertain)
        .then(b.date.cmp(&a.date))
        .then(b.confidence.cmp(&a.confidence))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use serde_json::json;

    fn rel(kind: &str, artist: &str, title: &str, tracks: &[&str]) -> Release {
        Release {
            artist: artist.to_owned(),
            title: title.to_owned(),
            date: "2026-12-07".to_owned(),
            kind: kind.to_owned(),
            cover: String::new(),
            mbid: format!("id-{kind}-{artist}-{title}"),
            confidence: 100,
            track_count: tracks.len(),
            tracks: tracks.iter().map(|t| (*t).to_owned()).collect(),
            source: "youtube".to_owned(),
            date_uncertain: false,
            other_ids: Vec::new(),
            tracklist_path: String::new(),
        }
    }

    fn titles(list: &[Release]) -> Vec<&str> {
        list.iter().map(|r| r.title.as_str()).collect()
    }

    /// The operator's report, with the rows his list really held on 2026-12-23:
    /// one album and four of its songs, each listed again as a single.
    #[test]
    fn a_single_whose_song_is_on_a_listed_album_is_not_shown() {
        let artist = "Crônicas de um Babaca";
        let album = "Sem Entender Porque Eu Ainda Faço Rap";
        let out = consolidate(vec![
            rel(
                "Single",
                artist,
                "Gente Boa Tbm Mata",
                &["Gente Boa Tbm Mata"],
            ),
            rel("Single", artist, "Camaleão", &["Camaleão"]),
            rel("Single", artist, "Comuna", &["Comuna"]),
            rel(
                "Album",
                artist,
                album,
                &["Vencer Na Vida ?", "Comuna", "Camaleão", "Camomila"],
            ),
        ]);
        // "Gente Boa Tbm Mata" is on no listed album: a real standalone single.
        assert_eq!(out.len(), 2);
        assert!(titles(&out).contains(&album));
        assert!(titles(&out).contains(&"Gente Boa Tbm Mata"));
    }

    #[test]
    fn a_single_without_a_tracklist_is_judged_by_its_title() {
        let out = consolidate(vec![
            rel("Single", "J. Cole", "Javari", &[]),
            rel("Single", "J. Cole", "Port Antonio", &[]),
            rel(
                "Album",
                "J. Cole",
                "4 Your Eyez Only",
                &["Immortal", "Javari (feat. X)"],
            ),
        ]);
        assert_eq!(titles(&out), vec!["4 Your Eyez Only", "Port Antonio"]);
    }

    #[test]
    fn credits_and_upload_labels_do_not_make_a_song_different() {
        for (single, track) in [
            ("Nunca Pares (feat. Papillon & Plutónio)", "Nunca Pares"),
            ("Nunca Pares", "Nunca Pares ft. Papillon"),
            ("Nunca Pares", "Slow J - Nunca Pares (Official Video)"),
            ("Nunca Pares [with Papillon]", "NUNCA PARES"),
        ] {
            let out = consolidate(vec![
                rel("Single", "Slow J", single, &[single]),
                rel("Album", "Slow J", "Afro Fado", &["Tata", track]),
            ]);
            assert_eq!(titles(&out), vec!["Afro Fado"], "{single} / {track}");
        }
    }

    #[test]
    fn another_recording_of_an_album_song_is_kept() {
        for single in [
            "Baiana (With L-Gante Extended Mix)",
            "Baiana (Remix)",
            "Baiana (Ao Vivo)",
            "Baiana (Acoustic)",
        ] {
            let out = consolidate(vec![
                rel("Single", "Barbatuques", single, &[single]),
                rel(
                    "Album",
                    "Barbatuques",
                    "Corpo do Som",
                    &["Baiana", "Barbapapa"],
                ),
            ]);
            assert_eq!(out.len(), 2, "{single} was hidden by the album version");
        }
    }

    #[test]
    fn a_song_of_the_same_name_by_another_artist_is_kept() {
        let out = consolidate(vec![
            rel("Single", "Sotam", "Atlas", &["Atlas"]),
            rel("Album", "Caio Ocean", "Mar", &["Atlas", "Estrelas"]),
        ]);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn a_short_release_is_hidden_only_when_all_of_it_is_on_the_album() {
        let album = rel(
            "Album",
            "Emicida",
            "AmarElo",
            &["Libre", "Ismália", "Principia"],
        );
        let whole = rel("Album", "Emicida", "Libre / Ismália", &["Libre", "Ismália"]);
        let partly = rel("Album", "Emicida", "Libre / Extra", &["Libre", "Extra"]);
        let out = consolidate(vec![album, whole, partly]);
        assert_eq!(out.len(), 2);
        assert!(!titles(&out).contains(&"Libre / Ismália"));
    }

    #[test]
    fn a_single_does_not_hide_another_single() {
        let out = consolidate(vec![
            rel("Single", "Emicida", "Libre", &["Libre"]),
            rel("Single", "Emicida", "Ismália", &["Ismália", "Libre"]),
        ]);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn one_record_under_two_artist_spellings_is_one_row() {
        // MusicBrainz says "Lamparina", the channel is called "Lamparina Oficial".
        let mut mb = rel("Album", "Lamparina", "Delírio Coletivo", &[]);
        mb.mbid = "mb".to_owned();
        mb.source = String::new();
        let mut yt = rel(
            "Album",
            "Lamparina Oficial",
            "Delírio Coletivo",
            &["A", "B"],
        );
        yt.mbid = "OLAK5uy_x".to_owned();
        yt.date = "2026-12-20".to_owned();
        yt.date_uncertain = true;
        let out = consolidate(vec![mb, yt]);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].mbid, "OLAK5uy_x",
            "the copy with a tracklist is kept"
        );
        assert_eq!(
            out[0].other_ids,
            vec!["mb"],
            "a dismissal of either must hold"
        );
        assert_eq!(out[0].date, "2026-12-07", "the real date wins");
        assert!(!out[0].date_uncertain);
    }

    #[test]
    fn a_title_track_single_never_replaces_its_album() {
        let mut single = rel("Single", "Froid", "Gado", &["Gado"]);
        single.date = "2026-12-20".to_owned(); // newer, so it is met first
        let out = consolidate(vec![
            single,
            rel("Album", "Froid", "Gado", &["Gado", "Pasto"]),
        ]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].kind, "Album");
    }

    #[test]
    fn titles_in_other_alphabets_are_not_all_the_same() {
        let out = consolidate(vec![
            rel("Single", "Кино", "Группа крови", &[]),
            rel("Single", "Кино", "Звезда", &[]),
        ]);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn a_tracklist_is_fetched_only_when_it_could_hide_a_single() {
        let mut album = rel("Album", "J. Cole", "4 Your Eyez Only", &[]);
        album.tracklist_path = "release/x".to_owned();
        let single = rel("Single", "J. Cole", "Javari", &[]);
        let other = rel("Single", "Froid", "Lobo", &[]);
        assert!(needs_tracklist(&album, std::slice::from_ref(&single)));
        assert!(!needs_tracklist(&album, std::slice::from_ref(&other)));
        assert!(!needs_tracklist(&single, std::slice::from_ref(&single)));
        album.tracks = vec!["Immortal".to_owned()];
        assert!(!needs_tracklist(&album, std::slice::from_ref(&single)));
    }

    #[test]
    fn recordings_come_from_a_release_or_from_the_longest_edition() {
        let release = json!({ "media": [
            { "tracks": [{ "title": "One" }, { "title": "Two" }] },
            { "tracks": [{ "title": "Three" }] },
        ]});
        assert_eq!(parse_recordings(&release), vec!["One", "Two", "Three"]);
        let group = json!({ "releases": [
            { "media": [{ "tracks": [{ "title": "One" }] }] },
            { "media": [{ "tracks": [{ "title": "One" }, { "title": "Bonus" }] }] },
        ]});
        assert_eq!(parse_recordings(&group), vec!["One", "Bonus"]);
        assert!(parse_recordings(&json!({ "error": "busy" })).is_empty());
    }

    #[test]
    fn a_dated_copy_is_met_before_an_undated_one_and_newest_first() {
        let mut undated = rel("Album", "A", "T", &[]);
        undated.date_uncertain = true;
        undated.date = "2026-12-20".to_owned();
        let old = rel("Album", "A", "U", &[]);
        let mut new = rel("Album", "A", "V", &[]);
        new.date = "2026-12-09".to_owned();
        let mut rs = [undated, old, new];
        rs.sort_by(release_order);
        assert_eq!(rs.map(|r| r.title), ["V", "U", "T"]);
    }
}
