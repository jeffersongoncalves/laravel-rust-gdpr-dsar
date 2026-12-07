![Laravel Rust GDPR DSAR](banners/laravel-rust-gdpr-dsar.png)

# Laravel Rust GDPR DSAR

[![Release](https://img.shields.io/github/v/release/jeffersongoncalves/laravel-rust-gdpr-dsar?style=flat-square)](https://github.com/jeffersongoncalves/laravel-rust-gdpr-dsar/releases)
[![Tests](https://img.shields.io/github/actions/workflow/status/jeffersongoncalves/laravel-rust-gdpr-dsar/tests.yml?branch=main&label=tests&style=flat-square)](https://github.com/jeffersongoncalves/laravel-rust-gdpr-dsar/actions/workflows/tests.yml)
[![License](https://img.shields.io/github/license/jeffersongoncalves/laravel-rust-gdpr-dsar?style=flat-square)](LICENSE.md)

GDPR data subject requests (Arts. 15 to 22) for [Laravel for Rust](https://laravel.com/rust): open a request, verify the requester, fulfil access and portability (a JSON export written to a disk, Arts. 15 and 20) and erasure (the privacy engine's anonymization, Art. 17) on their own, answer the other rights by hand, track the one-month deadline and its one-time two-month extension (Art. 12(3)) and list overdue requests. Exports and erasure run on [laravel-rust-privacy](https://github.com/jeffersongoncalves/laravel-rust-privacy) over the models declared on [laravel-rust-gdpr](https://github.com/jeffersongoncalves/laravel-rust-gdpr).

Rust port of [jeffersongoncalves/laravel-gdpr-dsar](https://github.com/jeffersongoncalves/laravel-gdpr-dsar).

> Laravel for Rust is in beta (0.x). This crate follows it and may break with it until 1.0.

## Installation

```toml
[dependencies]
laravel-rust-gdpr = { git = "https://github.com/jeffersongoncalves/laravel-rust-gdpr" }
laravel-rust-gdpr-dsar = { git = "https://github.com/jeffersongoncalves/laravel-rust-gdpr-dsar" }
```

```rust
use laravel_rust_gdpr::{Field, GdprServiceProvider, ModelSpec, Strategy};
use laravel_rust_gdpr_dsar::GdprDsarServiceProvider;

Application::configure()
    .with_providers(|providers| {
        providers.add(
            GdprServiceProvider::new()
                .model(ModelSpec::new("User", "users").field(Field::new("email").anonymize(Strategy::Mask)))
                .model(ModelSpec::new("Order", "orders").field(Field::new("address"))),
        );
        // A subject's data: their own row (a model named like the subject's kind) plus related rows.
        providers.add(GdprDsarServiceProvider::new().related("Order", "user_id"));
    })
```

The provider adds the `gdpr_dsar_requests` migration and `gdpr:dsar-overdue` (schedule it daily if you want a reminder).

| Env | Default | |
|---|---|---|
| `GDPR_DSAR_DEADLINE_MONTHS` | `1` | Months to answer (Art. 12(3)) |
| `GDPR_DSAR_EXTENSION_MONTHS` | `2` | One-time extension for complex or numerous requests |
| `GDPR_DSAR_DISK` | default disk | Where exports are written |
| `GDPR_DSAR_DIRECTORY` | `gdpr/dsar` | Directory of the export files |

## Usage

```rust
use laravel_rust_gdpr_dsar::{self as dsar, RequestType, Requester};
use laravel_rust_privacy::Subject;

let mut request = dsar::open(RequestType::Access, None, Requester {
    name: Some("Ana".into()),
    email: Some("ana@example.com".into()),
    details: None,
}).await?;

dsar::verify(&mut request, Some(&Subject::new("User", user.id))).await?;  // identity checked
dsar::fulfil(&mut request, Some("Sent by email")).await?;                   // writes gdpr/dsar/request-1.json
request.export_path;                                                         // Some("gdpr/dsar/request-1.json")

// Erasure: fulfil() anonymizes every record of the subject.
// Complex request? Push the deadline back two months, once, within the first month:
dsar::extend(&mut request, "Numerous requests").await?;
// Rectification, restriction, objection and automated decisions are answered by hand:
dsar::complete(&mut request, Some("Profiling stopped.")).await?;
dsar::reject(&mut request, "Identity not confirmed").await?;

dsar::overdue().await?;                 // open requests past due_at
dsar::export(&subject).await?;          // {"User": [{..}], "Order": [{..}, {..}]}
dsar::erase(&subject).await?;           // number of records anonymized
```

## Errors

Every function returns `laravel::Result`. `fulfil` fails for a closed or unverified request, a type answered by hand, or a request without a subject; `complete` and `reject` fail for a closed request; `extend` fails for a closed, already extended or overdue request. Erasure follows each field's strategy and is tombstoned and audited by the engine.

Differences from the PHP package: subjects are `Subject { kind, id }` (no morph relation) and related records are declared with `.related(model, column)` instead of a `ResolvesDataSubject` contract; there are no events (read the returned request, or call `overdue()`).

## Testing

```bash
cargo test
```

On Windows, run the database tests in Docker (`rust:1`); SQLite paths on `D:\` trip the test database.

## License

The MIT License (MIT). See [LICENSE](LICENSE.md).
