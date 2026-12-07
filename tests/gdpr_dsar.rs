use laravel::config::Env;
use laravel::db::{self, values};
use laravel::testing::prelude::*;
use laravel_rust_gdpr::{Field, GdprServiceProvider, ModelSpec, Strategy};
use laravel_rust_gdpr_dsar::{
    GdprDsarServiceProvider, RequestType, Requester, complete, export, extend, fulfil, open,
    overdue, reject, verify,
};
use laravel_rust_privacy::Subject;

fn app(months: &'static str) -> Application {
    Application::configure()
        .replace_env(Env::from_iter([
            ("APP_ENV", "testing"),
            (
                "APP_KEY",
                "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            ),
            ("SESSION_DRIVER", "memory"),
            ("DB_CONNECTION", "primary"),
            ("DATABASE_URL", "sqlite::memory:"),
            ("GDPR_DSAR_DEADLINE_MONTHS", months),
        ]))
        .with_providers(|providers| {
            providers.add(
                GdprServiceProvider::new()
                    .model(
                        ModelSpec::new("User", "users")
                            .field(Field::new("email").anonymize(Strategy::Mask)),
                    )
                    .model(ModelSpec::new("Order", "orders").field(Field::new("address"))),
            );
            providers.add(GdprDsarServiceProvider::new().related("Order", "user_id"));
        })
        .refresh_database()
        .create()
}

async fn seed() -> laravel::Result<()> {
    let connection = db::default_connection()?;
    connection
        .schema()
        .create("users", |table| {
            table.id();
            table.string("email").nullable();
            table.timestamps();
        })
        .await?;
    connection
        .schema()
        .create("orders", |table| {
            table.id();
            table.big_integer("user_id");
            table.string("address").nullable();
            table.timestamps();
        })
        .await?;
    db::table("users")
        .insert(values! { email: "ana@example.com" })
        .await?;
    for address in ["Rua A, 1", "Rua B, 2"] {
        db::table("orders")
            .insert(values! { user_id: 1_i64, address: address })
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn access_exports_and_deletion_erases_the_subjects_records() {
    app("0")
        .scope(async || {
            seed().await?;
            laravel::storage::fake("local")?;
            let ana = Subject::new("User", 1);

            let data = export(&ana).await?;
            assert_eq!(data["User"][0]["email"], "ana@example.com");
            assert_eq!(data["Order"].as_array().map(Vec::len), Some(2));

            let mut access = open(RequestType::Access, None, Requester::default()).await?;
            assert!(fulfil(&mut access, None).await.is_err(), "not verified yet");
            verify(&mut access, Some(&ana)).await?;
            fulfil(&mut access, Some("Sent by email")).await?;
            assert_eq!(access.status, "completed");
            assert_eq!(
                access.export_path.as_deref(),
                Some("gdpr/dsar/request-1.json")
            );
            let file = laravel::storage::default_disk()?
                .get(access.export_path.as_deref().unwrap())
                .await?;
            assert!(String::from_utf8_lossy(&file).contains("Rua B, 2"));
            assert!(fulfil(&mut access, None).await.is_err(), "already closed");

            let mut erasure = open(RequestType::Erasure, Some(&ana), Requester::default()).await?;
            verify(&mut erasure, None).await?;
            fulfil(&mut erasure, None).await?;
            let data = export(&ana).await?;
            assert_eq!(data["User"][0]["email"], "a**************");
            assert!(data["Order"][0]["address"].is_null());
            Ok::<(), laravel::Error>(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn manual_requests_are_completed_or_rejected_and_tracked_when_overdue() {
    app("0")
        .scope(async || {
            let requester = Requester {
                name: Some("Ana".into()),
                email: Some("ana@example.com".into()),
                details: Some("Stop profiling me for ads.".into()),
            };
            let mut objection = open(RequestType::Objection, None, requester).await?;
            verify(&mut objection, Some(&Subject::new("User", 1))).await?;
            assert!(
                fulfil(&mut objection, None).await.is_err(),
                "answered by hand"
            );

            assert_eq!(overdue().await?.len(), 1, "deadline of 0 months");
            assert!(
                extend(&mut objection, "Complex").await.is_err(),
                "past its deadline"
            );
            complete(&mut objection, Some("Profiling stopped.")).await?;
            assert!(overdue().await?.is_empty());

            let mut rectification =
                open(RequestType::Rectification, None, Requester::default()).await?;
            reject(&mut rectification, "Identity not confirmed").await?;
            assert_eq!(rectification.status, "rejected");
            assert!(complete(&mut rectification, None).await.is_err());
            Ok::<(), laravel::Error>(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn the_deadline_is_a_month_extended_once_by_two() {
    app("1")
        .scope(async || {
            let mut request = open(RequestType::Restriction, None, Requester::default()).await?;
            let month = request.due_at.duration_since(request.created_at).as_secs() / 86_400;
            assert!((28..=31).contains(&month), "one month, got {month} days");

            extend(&mut request, "Numerous requests").await?;
            let total = request.due_at.duration_since(request.created_at).as_secs() / 86_400;
            assert!((89..=92).contains(&total), "three months, got {total} days");
            assert_eq!(
                request.extension_reason.as_deref(),
                Some("Numerous requests")
            );
            assert!(extend(&mut request, "Again").await.is_err(), "only once");
            assert!(overdue().await?.is_empty());
            Ok::<(), laravel::Error>(())
        })
        .await
        .unwrap();
}
