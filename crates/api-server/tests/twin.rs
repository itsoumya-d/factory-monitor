//! The factory twin over HTTP.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::sync::Arc;

use api_server::config::Config;
use api_server::repo::InMemoryRepo;
use api_server::routes::build_router;
use api_server::state::AppState;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

fn server(cfg: Config) -> Router {
    build_router(Arc::new(AppState::new(cfg, Arc::new(InMemoryRepo::new()))))
}

async fn call(app: &Router, method: &str, params: Value) -> (StatusCode, Value) {
    let request = Request::post(format!("/api/v1/twin/{method}"))
        .header("content-type", "application/json")
        .body(Body::from(params.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 25)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

fn scratch(name: &str) -> PathBuf {
    let file = std::env::temp_dir().join(format!("{name}-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&file);
    file
}

#[tokio::test]
async fn from_a_scan_to_robots_that_work_and_a_restart_in_between() {
    let file = scratch("twin-api");
    let cfg = Config {
        twin_file: Some(file.clone()),
        // The twin has a limit of its own: this one would stop every scan.
        request_timeout_ms: 1,
        ..Config::default()
    };
    let app = server(cfg.clone());
    let (status, body) = call(&app, "state", json!({})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["error"].as_str().unwrap().contains("no scan yet"));

    let (status, body) = call(&app, "start_demo", json!({ "scene": "workshop" })).await;
    assert_eq!(status, StatusCode::OK, "{}", body["error"]);
    let tape = body["ok"]["state"]["demo_tape"].clone();
    assert!(body["ok"]["state"]["proposal"].is_null());

    // Another server on the same file goes on where the first one stopped, as
    // `shado-twin mcp` does.
    let app = server(cfg);
    for id in ["room:length", "room:width"] {
        let answer = json!({ "id": id, "measured_m": tape[id] });
        assert_eq!(call(&app, "answer", answer).await.0, StatusCode::OK);
    }
    let (_, body) = call(&app, "state", json!({})).await;
    assert!(!body["ok"]["proposal"]["assignments"][0]["job_id"].is_null());
    let run = json!({ "hours": 0.1, "track_s": [0, 60] });
    let (status, body) = call(&app, "simulate", run).await;
    assert_eq!(status, StatusCode::OK, "{}", body["error"]);
    assert!(!body["ok"]["run"]["frames"].as_array().unwrap().is_empty());
    std::fs::remove_file(file).unwrap();
}

#[tokio::test]
async fn a_broken_file_and_a_slow_answer_are_reported() {
    let file = scratch("twin-broken");
    std::fs::write(&file, "{ half a file").unwrap();
    let app = server(Config {
        twin_file: Some(file.clone()),
        ..Config::default()
    });
    let (status, body) = call(&app, "state", json!({})).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(body["error"].as_str().unwrap().contains("site file"));
    // Nobody's site is thrown away to get going again.
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ half a file");
    std::fs::remove_file(file).unwrap();

    let app = server(Config {
        twin_timeout_ms: 5,
        ..Config::default()
    });
    let (status, _) = call(&app, "start_demo", json!({ "scene": "workshop" })).await;
    assert_eq!(status, StatusCode::GATEWAY_TIMEOUT);
}

#[tokio::test]
async fn the_twin_asks_for_the_key_too() {
    let app = server(Config {
        api_key: Some("river-owe-brick-sunny-mine".into()),
        ..Config::default()
    });
    let (status, _) = call(&app, "state", json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
