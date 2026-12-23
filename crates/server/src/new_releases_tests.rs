//! The nightly new-releases sweep from end to end: a real database, a stand-in
//! for `MusicBrainz` on localhost and a stand-in for `yt-dlp` on `PATH`.
//!
//! The parts are tested where they live; this is the test that they are wired
//! together, which is where the reported bug was: every rule about one release
//! held, and nothing ever looked at two of them at once.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use axum::body::to_bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::{Extension, Json};
use mh_db::library::{get_or_create_library, set_track_artists, upsert_track, NewTrack};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::auth::Session;
use crate::discovery::{self, Discovery};
use crate::AppState;

const ANNIVERSARY: &str = "92c7ce66-2316-4bbf-9d38-cbf842b9507f";

/// Days ago as `YYYYMMDD`, the way yt-dlp writes dates.
fn ymd(days_ago: i64) -> String {
    (chrono::Utc::now() - chrono::Duration::days(days_ago))
        .format("%Y%m%d")
        .to_string()
}

/// A playlist id of the length `YouTube` uses; shorter ones are refused.
fn playlist(name: &str) -> String {
    format!("OLAK5uy_{name:x<33}")
}

/// A `yt-dlp` that knows one channel, "Zqband", and writes down how it was called.
fn fake_ytdlp(dir: &std::path::Path) {
    let song = |title: &str, date: &str| json!({ "title": title, "release_date": date });
    let recent = ymd(10);
    let thumb = json!([{ "width": 640, "url": "https://i9.ytimg.com/x.jpg?sqp=1" }]);
    let files = [
        (
            "shelf".to_owned(),
            json!({ "entries": [
                { "id": playlist("album"), "title": "Whole Record" },
                { "id": playlist("old"), "title": "Old Record" },
                { "id": playlist("stale"), "title": "Untouched Record" },
                { "id": playlist("ahead"), "title": "Ahead" },
                { "id": playlist("alone"), "title": "Alone" },
                { "id": playlist("empty"), "title": "Withdrawn" },
            ]}),
        ),
        (
            playlist("album"),
            json!({ "modified_date": recent, "thumbnails": thumb, "entries": [
                song("Ahead", &recent), song("Middle", &recent), song("Last", &recent),
                song("Closing", &recent),
            ]}),
        ),
        (
            playlist("old"),
            json!({ "modified_date": recent, "thumbnails": thumb, "entries": [
                song("Classic", "20130909"), song("Hit", "20130909"),
            ]}),
        ),
        (
            playlist("stale"),
            json!({ "modified_date": "20190101", "entries": [] }),
        ),
        (
            playlist("ahead"),
            json!({ "modified_date": recent, "thumbnails": thumb,
                    "entries": [song("Ahead", &recent)] }),
        ),
        (
            playlist("alone"),
            json!({ "modified_date": recent, "thumbnails": thumb,
                    "entries": [song("Alone", &recent)] }),
        ),
        (
            playlist("empty"),
            json!({ "modified_date": recent, "entries": [] }),
        ),
    ];
    for (name, body) in files {
        std::fs::write(dir.join(name), body.to_string()).unwrap();
    }
    let script = r#"#!/bin/sh
dir=$(dirname "$0")
for last; do :; done
echo "$*" >> "$dir/calls"
case "$last" in
  */releases) cat "$dir/shelf" ;;
  *playlist?list=*) cat "$dir/${last##*list=}" ;;
  ytsearch*:"Zqband "*)
    song=${last#*:Zqband }
    [ "$song" = "Not Up Yet" ] && song="Something Else"
    echo "{\"id\":\"vid12345\",\"title\":\"Zqband - $song\",\"duration\":200}" ;;
  *) exit 1 ;;
esac
"#;
    let path = dir.join("yt-dlp");
    std::fs::write(&path, script).unwrap();
    let mut mode = std::fs::metadata(&path).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut mode, 0o755);
    std::fs::set_permissions(&path, mode).unwrap();
}

/// A `MusicBrainz` that is busy the first time and then knows one anniversary
/// album, one of its songs as a single, and one single that is on no album.
async fn fake_musicbrainz() -> String {
    let day = |n: i64| {
        (chrono::Utc::now() - chrono::Duration::days(n))
            .format("%Y-%m-%d")
            .to_string()
    };
    let group = |id: &str, title: &str, kind: &str| {
        json!({ "id": id, "title": title, "first-release-date": day(12),
                "primary-type": kind, "artist-credit": [{ "name": "Zqband" }] })
    };
    let groups = json!({ "release-groups": [
        group(ANNIVERSARY, "Anniversary", "Album"),
        group("00000000-0000-4000-8000-000000000001", "Bonus", "Single"),
        group("00000000-0000-4000-8000-000000000002", "Standalone", "Single"),
        // The same record the channel has, under MusicBrainz's own id.
        group("00000000-0000-4000-8000-000000000003", "Whole Record", "Album"),
    ]})
    .to_string();
    let editions = json!({ "releases": [{ "media": [{ "tracks": [
        { "title": "Opening" }, { "title": "Bonus" }, { "title": "Not Up Yet" },
    ]}]}]})
    .to_string();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut busy = true;
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap();
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            let (status, body) = if std::mem::take(&mut busy) {
                (503, r#"{"error":"busy"}"#)
            } else if request.starts_with("GET /release-group?") {
                (200, groups.as_str())
            } else if request.contains(ANNIVERSARY) && request.contains("release-group=") {
                (200, editions.as_str())
            } else {
                (404, r#"{"error":"Not Found"}"#)
            };
            let answer = format!(
                "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(answer.as_bytes()).await.unwrap();
        }
    });
    base
}

async fn body(res: Response) -> Value {
    let bytes = to_bytes(res.into_body(), 1 << 20).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

/// Index one song by "Zqband" for this listener.
async fn own(pool: &mh_db::Pool, library_id: i32, title: &str) -> uuid::Uuid {
    let abs = format!("/music/users/sam/downloads/{title}.opus");
    let track = NewTrack {
        id: mh_core::ids::track_id(&abs),
        library_id,
        rel_path: format!("{title}.opus"),
        abs_path: abs,
        title: title.to_owned(),
        artist: "Zqband".to_owned(),
        artist_id: mh_core::ids::artist_id("Zqband"),
        album_artist: String::new(),
        album: String::new(),
        album_id: None,
        track_no: 0,
        disc_no: 0,
        year: 0,
        genre: String::new(),
        duration_sec: 100,
        size_bytes: 1,
        has_cover: false,
        is_book: false,
        mtime: None,
    };
    upsert_track(pool, &track).await.unwrap();
    set_track_artists(pool, track.id, "Zqband").await.unwrap();
    track.id
}

/// The titles on screen, sorted.
async fn listed(app: &AppState, session: &Session) -> Vec<String> {
    let query = serde_json::from_value(json!({})).unwrap();
    let res =
        discovery::new_releases(State(app.clone()), Extension(session.clone()), Query(query)).await;
    let mut titles: Vec<String> = body(res).await["releases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["title"].as_str().unwrap().to_owned())
        .collect();
    titles.sort();
    titles
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // one story, told in order
async fn the_nightly_sweep_lists_each_song_once() {
    let Ok(admin_url) = std::env::var("DATABASE_URL") else {
        return;
    };
    let (server, _) = admin_url.rsplit_once('/').unwrap();
    let name = format!("mh_sweep_{}", uuid::Uuid::new_v4().simple());
    let admin = PgPoolOptions::new().connect(&admin_url).await.unwrap();
    sqlx::query(&format!("CREATE DATABASE {name}"))
        .execute(&admin)
        .await
        .unwrap();
    let url = format!("{server}/{name}");
    let pool = PgPoolOptions::new().connect(&url).await.unwrap();
    mh_db::migrate(&pool).await.unwrap();

    let bin = tempfile::tempdir().unwrap();
    fake_ytdlp(bin.path());
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{}:{path}", bin.path().display()));

    // Sam plays Zqband, whose channel is already known.
    let user_id = mh_db::users::upsert(&pool, "kc", "sam", "Sam")
        .await
        .unwrap();
    let lib = get_or_create_library(&pool, "/music/users/sam/downloads", "sam", "user", "sam")
        .await
        .unwrap();
    let played = own(&pool, lib, "Favourite").await;
    assert!(mh_db::mutate::scrobble(&pool, user_id, played)
        .await
        .unwrap());
    mh_db::discovery::set_artist_channel(
        &pool,
        "zqband",
        "UCxxxxxxxxxxxxxxxxxxxxxx",
        "Zqband Official",
        "song",
    )
    .await
    .unwrap();

    let config = mh_core::Config::load(|k| match k {
        "OIDC_ISSUER" => Some("https://kc/realms/x".to_owned()),
        "OIDC_CLIENT_SECRET" => Some("s".to_owned()),
        "DATABASE_URL" => Some(url.clone()),
        _ => None,
    })
    .unwrap();
    let mut app = AppState::for_test(config, pool.clone());
    app.discovery = Arc::new(Discovery::with_musicbrainz(
        app.config.clone(),
        fake_musicbrainz().await,
    ));
    let session = Session {
        user_id,
        username: "sam".to_owned(),
        display_name: "Sam".to_owned(),
    };

    discovery::precompute_once(&pool, &app.discovery)
        .await
        .unwrap();

    // "Ahead" is on Whole Record and "Bonus" on Anniversary, so neither is listed
    // beside its album; the 2013 record is not new; the two real singles stay.
    let want = ["Alone", "Anniversary", "Standalone", "Whole Record"];
    assert_eq!(listed(&app, &session).await, want);
    let rows = mh_db::discovery::cached_new_releases(&pool, user_id)
        .await
        .unwrap();
    assert!(
        rows.iter().all(|r| r.artist == "Zqband"),
        "a channel's name was shown as the artist"
    );
    assert!(rows.iter().all(|r| !r.date_uncertain));

    // The next night answers from the cache and says the same, without reading a
    // single playlist again.
    let calls = || std::fs::read_to_string(bin.path().join("calls")).unwrap();
    let before = calls().matches("playlist?list=").count();
    discovery::precompute_once(&pool, &app.discovery)
        .await
        .unwrap();
    assert_eq!(listed(&app, &session).await, want);
    assert_eq!(calls().matches("playlist?list=").count(), before);

    // A single downloaded since then leaves the list at once.
    own(&pool, lib, "Alone").await;
    assert_eq!(
        listed(&app, &session).await,
        ["Anniversary", "Standalone", "Whole Record"]
    );

    // An album without a playlist opens from its MusicBrainz tracklist, and a song
    // that is not up yet is left out rather than replaced by another one.
    let open = |artist: &str, title: &str, mbid: &str| {
        let query = json!({ "artist": artist, "title": title, "mbid": mbid });
        discovery::release_tracks(
            State(app.clone()),
            Query(serde_json::from_value(query).unwrap()),
        )
    };
    let res = open("Zqband", "Anniversary", ANNIVERSARY).await;
    assert_eq!(res.status(), StatusCode::OK);
    let album = body(res).await;
    let songs: Vec<&str> = album["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["title"].as_str().unwrap())
        .collect();
    assert_eq!(songs, ["Opening", "Bonus"]);
    assert_eq!(album["trackCount"], 2);

    let unknown = "00000000-0000-4000-8000-00000000000f";
    for (artist, title, mbid, status) in [
        ("Zqband", "", "", StatusCode::BAD_REQUEST),
        ("Zqband", "Nowhere", "", StatusCode::NOT_FOUND),
        ("Zqband", "Nowhere", unknown, StatusCode::NOT_FOUND),
    ] {
        assert_eq!(
            open(artist, title, mbid).await.status(),
            status,
            "{title} {mbid}"
        );
    }

    // Dismissing the row that stands for two copies of a record dismisses both.
    let dismiss = json!({ "artist": "Zqband", "title": "Whole Record",
                          "mbid": "00000000-0000-4000-8000-000000000003" });
    let res = discovery::dismiss_release(
        State(app.clone()),
        Extension(session.clone()),
        Json(serde_json::from_value(dismiss).unwrap()),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    discovery::precompute_once(&pool, &app.discovery)
        .await
        .unwrap();
    assert_eq!(listed(&app, &session).await, ["Anniversary", "Standalone"]);

    drop(app);
    drop(pool);
    sqlx::query(&format!("DROP DATABASE {name} WITH (FORCE)"))
        .execute(&admin)
        .await
        .unwrap();
}
