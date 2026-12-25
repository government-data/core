//! The live stream: a change reaches an open stream without a reload, a
//! reconnecting browser gets what it missed (`Last-Event-ID`), a person
//! without the permission gets nothing, and the stream ends with the
//! session.

use super::*;

async fn open(w: &World, who: &Browser, last_event_id: Option<&str>) -> axum::body::BodyDataStream {
    let mut request = Request::get("/notifications/stream").header("cookie", &who.cookie);
    if let Some(id) = last_event_id {
        request = request.header("last-event-id", id);
    }
    let response = w
        .app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    assert_eq!(response.headers()["x-accel-buffering"], "no");
    response.into_body().into_data_stream()
}

#[tokio::test]
async fn a_change_reaches_the_open_streams_of_who_may_see_it() {
    let db = testkit::spawn_test_db().await;
    seed(&db.pool).await;
    let w = world(&db.pool).await;
    let admin = sign_in(&w.app, ADMIN).await;
    let viewer = sign_in(&w.app, VIEWER).await;
    let mut admin_stream = open(&w, &admin, None).await;
    let mut viewer_stream = open(&w, &viewer, None).await;
    let (mut a, mut v) = (String::new(), String::new());

    as_module(
        &w,
        "PUT",
        "quality:cut:7",
        Some(cut("running", json!("admin"))),
    )
    .await;
    let (id, data) = next_event(&mut admin_stream, &mut a, Duration::from_secs(5))
        .await
        .expect("live");
    assert_eq!(data["key"], json!("quality:cut:7"));
    assert_eq!(data["state"], json!("running"));
    assert!(
        data.get("personal").is_none(),
        "a live event leaves the person's state out"
    );
    assert_eq!(id, data["seq"].to_string());

    // The same row advances.
    let mut later = cut("running", json!("admin"));
    later["progress"]["step"] = json!(3);
    as_module(&w, "PUT", "quality:cut:7", Some(later)).await;
    let (_, data) = next_event(&mut admin_stream, &mut a, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(data["progress"]["step"], json!(3));

    // The viewer, without the admin role, got nothing.
    assert!(
        next_event(&mut viewer_stream, &mut v, Duration::from_millis(1500))
            .await
            .is_none()
    );

    // A browser that reconnects with the first id gets what came after.
    let mut replayed = open(&w, &admin, Some(&id)).await;
    let mut r = String::new();
    let (_, data) = next_event(&mut replayed, &mut r, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(data["progress"]["step"], json!(3));
    assert!(
        data["personal"].is_object(),
        "a replayed one carries the person's state"
    );
    // The viewer reconnecting from 0 gets none of the admin's.
    let mut viewer_replay = open(&w, &viewer, Some("0")).await;
    let mut vr = String::new();
    assert!(
        next_event(&mut viewer_replay, &mut vr, Duration::from_millis(800))
            .await
            .is_none()
    );
}

#[tokio::test]
async fn the_stream_needs_a_live_session_and_does_not_keep_it_alive() {
    let db = testkit::spawn_test_db().await;
    seed(&db.pool).await;
    let w = world(&db.pool).await;
    let admin = sign_in(&w.app, ADMIN).await;
    let before: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
        "SELECT last_seen_at FROM admin_sessions ORDER BY last_seen_at DESC LIMIT 1",
    )
    .fetch_one(&w.pool)
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _stream = open(&w, &admin, None).await;
    let after: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
        "SELECT last_seen_at FROM admin_sessions ORDER BY last_seen_at DESC LIMIT 1",
    )
    .fetch_one(&w.pool)
    .await
    .unwrap();
    assert_eq!(before, after, "opening the stream is not the person's use");

    let nobody = Browser {
        cookie: "session=gone".into(),
        csrf: String::new(),
    };
    let response = w
        .app
        .clone()
        .oneshot(
            Request::get("/notifications/stream")
                .header("cookie", &nobody.cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}
