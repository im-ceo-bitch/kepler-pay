//! Run only against a newly provisioned disposable T02 runtime database.
use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use serde_json::{json, Value};
use spyderpay_api::lab_api::{self, LabState};
use spyderpay_storage::runtime::RuntimeStore;
use tower::ServiceExt;
async fn call(app: &Router, token: u8, path: &str, data: Value) -> (StatusCode, Value) {
    let auth = format!("Bearer {}", format!("{token:02x}").repeat(32));
    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(path)
                .header("authorization", auth)
                .header("content-type", "application/json")
                .body(Body::from(data.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = r.status();
    let data = to_bytes(r.into_body(), 1_048_576).await.unwrap();
    let body: Value = serde_json::from_slice(&data).unwrap();
    assert_eq!(body["real_money"], false);
    (status, body)
}
#[tokio::test]
#[ignore = "requires newly provisioned disposable T02 runtime database, separate from R06 test run"]
async fn local_http_boundary_and_persistence() {
    let store = RuntimeStore::local_http_test(
        &std::env::var("SPYDERPAY_RUST_HTTP_DSN").expect("isolated DSN required"),
    )
    .unwrap();
    let key = [42; 32];
    let anchor = store
        .initialize(&key, lab_api::now().unwrap())
        .await
        .unwrap();
    let app = lab_api::router(
        LabState::open(
            store,
            key,
            anchor,
            [[1; 32], [2; 32], [3; 32]],
            lab_api::now().unwrap() + 600,
        )
        .await
        .unwrap(),
    );
    let (status, body) = call(&app, 1, "/lab/v1/query", json!({"action":"cards"})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"], json!([]));
    let (status, body) = call(
        &app,
        1,
        "/lab/v1/command",
        json!({"action":"link","request_id":"http-link-001","fixture":"virtual-card-alice"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let ch = body["data"]["id"].as_str().unwrap();
    // A second fixture account must not inspect or confirm this challenge.
    assert_eq!(
        call(
            &app,
            2,
            "/lab/v1/query",
            json!({"action":"challenge","id":ch})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &app,
            2,
            "/lab/v1/command",
            json!({"action":"confirm","challenge":ch,"code":"000000"})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    // Invalid format cannot accidentally equal a valid six-digit OTP.
    assert_eq!(
        call(
            &app,
            1,
            "/lab/v1/command",
            json!({"action":"confirm","challenge":ch,"code":"invalid"})
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (_, body) = call(
        &app,
        1,
        "/lab/v1/query",
        json!({"action":"challenge","id":ch}),
    )
    .await;
    assert_eq!(body["data"]["attempts_remaining"], 4);
    let (status,body)=call(&app,3,"/lab/v1/command",json!({"action":"create_invoice","request_id":"http-invoice-001","amount":150000,"ttl":900})).await;
    assert_eq!(status, StatusCode::OK);
    let id = body["data"]["id"].as_str().unwrap();
    let (status, preview) = call(
        &app,
        1,
        "/lab/v1/query",
        json!({"action":"invoice","id":id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(preview["data"]["amount"], 150000);
    // Full OTP payment/refund is covered by the domain dispatch test and R06 PG test;
    // this HTTP test deliberately does not expose the issuer secret or anchor over HTTP.
}
