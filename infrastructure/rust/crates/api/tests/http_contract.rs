use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use serde_json::{json, Value};
use spyderpay_api::router;
use spyderpay_storage::SchemaProbe;
use tower::ServiceExt;

fn app() -> Router {
    router(SchemaProbe::local("postgres://spyder_rust_probe@127.0.0.1:1/spyderpay_test").unwrap())
}

async fn call(app: Router, method: &str, path: &str, body: Body) -> (StatusCode, Value) {
    let response = app
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .body(body)
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    let status = response.status();
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

#[tokio::test]
async fn liveness_matches_reference_json() {
    assert_eq!(
        call(app(), "GET", "/health/live", Body::empty()).await,
        (
            StatusCode::OK,
            json!({"alive":true,"real_money":false,"api_version":3})
        )
    );
}

#[tokio::test]
async fn readiness_never_enables_payment_traffic() {
    assert_eq!(
        call(app(), "GET", "/health/ready", Body::empty()).await,
        (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":"rust_migration_incomplete"})
        )
    );
}

#[tokio::test]
async fn all_financial_routes_fail_closed() {
    for path in [
        "/v3/transfers",
        "/v3/invoices",
        "/v3/ops/ready",
        "/v3/bank/dispatch",
    ] {
        for method in ["GET", "POST"] {
            assert_eq!(
                call(app(), method, path, Body::empty()).await.0,
                StatusCode::SERVICE_UNAVAILABLE
            );
        }
    }
}

#[tokio::test]
async fn rejects_invalid_health_request() {
    assert_eq!(
        call(app(), "GET", "/health/live?x=1", Body::empty())
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(app(), "POST", "/health/live", Body::empty()).await.0,
        StatusCode::METHOD_NOT_ALLOWED
    );
    assert_eq!(
        call(app(), "GET", "/health/live", Body::from("x")).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(app(), "GET", "/health/%6cive", Body::empty()).await.0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn unavailable_database_is_not_ready() {
    assert_eq!(
        call(app(), "GET", "/health/db", Body::empty()).await,
        (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"db_ready":false,"real_money":false})
        )
    );
}

#[tokio::test]
async fn unknown_route_is_not_found() {
    assert_eq!(
        call(app(), "GET", "/unknown", Body::empty()).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL migrated to v9 and dedicated read-only probe role"]
async fn live_postgres_v9_probe_is_ready_but_payments_remain_disabled() {
    let dsn = std::env::var("SPYDERPAY_RUST_PG_DSN").expect("test probe DSN required");
    let app = router(SchemaProbe::local(&dsn).expect("test DSN required"));
    assert_eq!(
        call(app.clone(), "GET", "/health/db", Body::empty()).await,
        (StatusCode::OK, json!({"db_ready":true,"real_money":false}))
    );
    assert_eq!(
        call(app, "GET", "/health/ready", Body::empty()).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
async fn migration_status_never_authorizes_cutover() {
    assert_eq!(
        call(app(), "GET", "/health/migration", Body::empty()).await,
        (
            StatusCode::OK,
            json!({"runtime":"rust_shadow","customer_traffic":false,"real_money":false,"cutover_allowed":false})
        )
    );
    assert_eq!(
        call(app(), "POST", "/health/migration", Body::empty())
            .await
            .0,
        StatusCode::METHOD_NOT_ALLOWED
    );
}
