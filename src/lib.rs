//! GDPR data subject requests (Arts. 15 to 22) for Laravel for Rust: open a request, verify the
//! requester, fulfil access and portability (a JSON export on a disk) or erasure (the privacy
//! engine's anonymization) on its own, answer the other rights by hand, track the one-month
//! deadline and its two-month extension (Art. 12(3)) and list overdue requests
//! (`gdpr:dsar-overdue`).

use laravel::config::{Config, Env};
use laravel::console::clap;
use laravel::container::Registrar;
use laravel::db::{self, col};
use laravel::foundation::ServiceProvider;
use laravel::model::{create, model, update};
use laravel::time::{Timestamp, ToSpan};
use laravel_rust_privacy::{Key, Record, Subject};
use serde_json::{Map, Value};

/// Data subject rights (GDPR Arts. 15 to 22).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestType {
    /// Art. 15: access the data.
    Access,
    /// Art. 16: rectify inaccurate data.
    Rectification,
    /// Art. 17: erasure ("right to be forgotten").
    Erasure,
    /// Art. 18: restrict processing.
    Restriction,
    /// Art. 20: portability to another controller.
    Portability,
    /// Art. 21: object to processing.
    Objection,
    /// Art. 22: not to be subject to a solely automated decision.
    AutomatedDecision,
}

impl RequestType {
    pub const ALL: [Self; 7] = [
        Self::Access,
        Self::Rectification,
        Self::Erasure,
        Self::Restriction,
        Self::Portability,
        Self::Objection,
        Self::AutomatedDecision,
    ];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Access => "access",
            Self::Rectification => "rectification",
            Self::Erasure => "erasure",
            Self::Restriction => "restriction",
            Self::Portability => "portability",
            Self::Objection => "objection",
            Self::AutomatedDecision => "automated_decision",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }

    /// Types [`fulfil`] handles on its own; the others are answered by hand, then [`complete`].
    #[must_use]
    pub fn is_automatic(self) -> bool {
        matches!(self, Self::Access | Self::Portability | Self::Erasure)
    }
}

/// `pending`, `completed` or `rejected`.
pub const PENDING: &str = "pending";
pub const COMPLETED: &str = "completed";
pub const REJECTED: &str = "rejected";

#[model(table = "gdpr_dsar_requests")]
pub struct DataSubjectRequest {
    pub id: i64,
    pub subject_type: Option<String>,
    pub subject_id: Option<String>,
    pub requester_name: Option<String>,
    pub requester_email: Option<String>,
    /// A [`RequestType`] as text.
    pub r#type: String,
    /// [`PENDING`], [`COMPLETED`] or [`REJECTED`].
    pub status: String,
    pub details: Option<String>,
    pub response: Option<String>,
    pub export_path: Option<String>,
    pub due_at: Timestamp,
    pub extended_at: Option<Timestamp>,
    pub extension_reason: Option<String>,
    pub verified_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl DataSubjectRequest {
    #[must_use]
    pub fn kind(&self) -> Option<RequestType> {
        RequestType::parse(&self.r#type)
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.status == PENDING
    }

    #[must_use]
    pub fn is_verified(&self) -> bool {
        self.verified_at.is_some()
    }

    #[must_use]
    pub fn is_overdue(&self) -> bool {
        self.is_open() && self.due_at < Timestamp::now()
    }

    #[must_use]
    pub fn subject(&self) -> Option<Subject> {
        Some(Subject::new(
            self.subject_type.clone()?,
            self.subject_id.clone()?,
        ))
    }
}

/// Who asks, when not (yet) a known user.
#[derive(Debug, Clone, Default)]
pub struct Requester {
    pub name: Option<String>,
    pub email: Option<String>,
    pub details: Option<String>,
}

/// Package config, from `GDPR_DSAR_*`.
#[derive(Debug, Clone)]
pub struct DsarConfig {
    /// `GDPR_DSAR_DEADLINE_MONTHS`, default 1 (Art. 12(3)).
    pub deadline_months: i64,
    /// `GDPR_DSAR_EXTENSION_MONTHS`, default 2: the one-time extension (Art. 12(3)).
    pub extension_months: i64,
    /// `GDPR_DSAR_DISK` (the default disk when unset) and `GDPR_DSAR_DIRECTORY` (`gdpr/dsar`).
    pub disk: Option<String>,
    pub directory: String,
    /// Other models holding a subject's data: (privacy model name, column holding the subject id).
    pub related: Vec<(String, String)>,
}

fn config() -> DsarConfig {
    laravel::config::config().section::<DsarConfig>().clone()
}

fn closed(request: &DataSubjectRequest) -> laravel::Result<()> {
    if request.is_open() {
        return Ok(());
    }
    Err(laravel::Error::msg(format!(
        "Request [{}] is already closed.",
        request.id
    )))
}

fn add_months(at: Timestamp, months: i64) -> laravel::Result<Timestamp> {
    Ok(at
        .to_zoned_datetime(laravel::time::tz::TimeZone::UTC)
        .checked_add(months.months())?
        .timestamp())
}

/// Open a request, due in `deadline_months` (calendar months, in UTC).
///
/// # Errors
///
/// When the insert fails.
pub async fn open(
    kind: RequestType,
    subject: Option<&Subject>,
    requester: Requester,
) -> laravel::Result<DataSubjectRequest> {
    let due_at = add_months(Timestamp::now(), config().deadline_months)?;
    create!(DataSubjectRequest {
        subject_type: subject.map(|s| s.kind.clone()),
        subject_id: subject.map(|s| s.id.clone()),
        requester_name: requester.name,
        requester_email: requester.email,
        r#type: kind.as_str(),
        status: PENDING,
        details: requester.details,
        response: None::<String>,
        export_path: None::<String>,
        due_at,
        extended_at: None::<Timestamp>,
        extension_reason: None::<String>,
        verified_at: None::<Timestamp>,
        completed_at: None::<Timestamp>,
    })
    .await
}

/// Mark the requester's identity as checked, attaching the subject when given.
///
/// # Errors
///
/// When the update fails.
pub async fn verify(
    request: &mut DataSubjectRequest,
    subject: Option<&Subject>,
) -> laravel::Result<()> {
    let (kind, id) = match subject {
        Some(s) => (Some(s.kind.clone()), Some(s.id.clone())),
        None => (request.subject_type.clone(), request.subject_id.clone()),
    };
    update!(request {
        verified_at: Some(Timestamp::now()),
        subject_type: kind,
        subject_id: id,
    })
    .await
}

/// Push the deadline back once by `extension_months` for a complex or numerous request
/// (Art. 12(3)). Tell the data subject, with `reason`, within the first deadline.
///
/// # Errors
///
/// When the request is closed, already extended or past its deadline; or the update fails.
pub async fn extend(request: &mut DataSubjectRequest, reason: &str) -> laravel::Result<()> {
    if !request.is_open() || request.extended_at.is_some() {
        return Err(laravel::Error::msg(format!(
            "Request [{}] is closed or was already extended.",
            request.id
        )));
    }
    if request.due_at < Timestamp::now() {
        return Err(laravel::Error::msg(format!(
            "Request [{}] is past its deadline: extend it within the first month.",
            request.id
        )));
    }
    let due_at = add_months(request.due_at, config().extension_months)?;
    update!(request {
        due_at: due_at,
        extended_at: Some(Timestamp::now()),
        extension_reason: Some(reason.to_owned()),
    })
    .await
}

/// Handle an automatic request (access and portability: export to a file; erasure: anonymize),
/// then complete it.
///
/// # Errors
///
/// When the request is closed, unverified, answered by hand, or has no subject; or when the
/// export or erasure fails.
pub async fn fulfil(
    request: &mut DataSubjectRequest,
    response: Option<&str>,
) -> laravel::Result<()> {
    closed(request)?;
    if !request.is_verified() {
        return Err(laravel::Error::msg(format!(
            "Verify the requester's identity before fulfilling request [{}].",
            request.id
        )));
    }
    let kind = request
        .kind()
        .filter(|kind| kind.is_automatic())
        .ok_or_else(|| {
            laravel::Error::msg(format!(
                "Requests of type [{}] are answered by hand: call complete() when done.",
                request.r#type
            ))
        })?;
    let subject = request.subject().ok_or_else(|| {
        laravel::Error::msg(format!(
            "Request [{}] has no data subject: pass one to verify().",
            request.id
        ))
    })?;
    if matches!(kind, RequestType::Access | RequestType::Portability) {
        let path = export_to_file(&subject, &format!("request-{}.json", request.id)).await?;
        update!(request {
            export_path: Some(path)
        })
        .await?;
    } else {
        erase(&subject).await?;
    }
    close(request, COMPLETED, response).await
}

/// Close a request answered by hand.
///
/// # Errors
///
/// When the request is closed or the update fails.
pub async fn complete(
    request: &mut DataSubjectRequest,
    response: Option<&str>,
) -> laravel::Result<()> {
    closed(request)?;
    close(request, COMPLETED, response).await
}

/// Refuse a request, with the reason (Art. 12(4)).
///
/// # Errors
///
/// When the request is closed or the update fails.
pub async fn reject(request: &mut DataSubjectRequest, reason: &str) -> laravel::Result<()> {
    closed(request)?;
    close(request, REJECTED, Some(reason)).await
}

async fn close(
    request: &mut DataSubjectRequest,
    status: &str,
    response: Option<&str>,
) -> laravel::Result<()> {
    update!(request {
        status: status,
        response: response.map(str::to_owned),
        completed_at: Some(Timestamp::now()),
    })
    .await
}

/// A key as the column most likely holds it: an integer when it parses as one.
fn key(id: &str) -> Key {
    id.parse::<i64>().map_or_else(|_| Key::from(id), Key::from)
}

/// Every record of the subject: `(privacy model name, key)`. The subject's own row when its
/// `kind` is a registered privacy model, plus the related models' rows pointing at it.
///
/// # Errors
///
/// When a query fails or a related model isn't registered.
pub async fn records(subject: &Subject) -> laravel::Result<Vec<(String, Key)>> {
    let privacy = laravel::config::config()
        .section::<laravel_rust_privacy::PrivacyConfig>()
        .clone();
    let mut found = Vec::new();
    if privacy.model(&subject.kind).is_ok() {
        found.push((subject.kind.clone(), key(&subject.id)));
    }
    for (name, column) in config().related {
        let spec = privacy.model(&name)?;
        let filter = match key(&subject.id) {
            Key::Int(id) => col(column.as_str()).eq(id),
            Key::Text(id) => col(column.as_str()).eq(id),
        };
        let rows: Vec<Record> = db::table(spec.table.as_str())
            .select([spec.key.as_str()])
            .filter(filter)
            .order_by(spec.key.as_str())
            .get()
            .await?;
        for row in rows {
            match row.0.get(&spec.key) {
                Some(Value::Number(n)) if n.is_i64() => {
                    found.push((name.clone(), Key::Int(n.as_i64().unwrap_or_default())))
                }
                Some(Value::String(text)) => found.push((name.clone(), Key::from(text.as_str()))),
                _ => {}
            }
        }
    }
    Ok(found)
}

/// The subject's declared personal data, grouped by privacy model: `{"User": [{..}], "Order": [..]}`.
///
/// # Errors
///
/// When a query fails.
pub async fn export(subject: &Subject) -> laravel::Result<Map<String, Value>> {
    let mut data = Map::new();
    for (model, id) in records(subject).await? {
        if let Some(row) = laravel_rust_privacy::export(&model, id).await? {
            let list = data
                .entry(model)
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(list) = list {
                list.push(Value::Object(row));
            }
        }
    }
    Ok(data)
}

/// [`export`] as pretty JSON at `<directory>/<filename>` on the configured disk. Returns the path.
///
/// # Errors
///
/// When the export or the write fails.
pub async fn export_to_file(subject: &Subject, filename: &str) -> laravel::Result<String> {
    let config = config();
    let path = format!("{}/{filename}", config.directory.trim_matches('/'));
    let json = serde_json::to_vec_pretty(&export(subject).await?)
        .map_err(|error| laravel::Error::msg(error.to_string()))?;
    let disk = match &config.disk {
        Some(name) => laravel::storage::disk(name)?,
        None => laravel::storage::default_disk()?,
    };
    disk.put(&path, json).await?;
    Ok(path)
}

/// Anonymize every record of the subject (each field's strategy; tombstoned and audited by the
/// engine). Returns how many records.
///
/// # Errors
///
/// When a query fails.
pub async fn erase(subject: &Subject) -> laravel::Result<usize> {
    let records = records(subject).await?;
    for (model, id) in &records {
        laravel_rust_privacy::anonymize(model, id.clone()).await?;
    }
    Ok(records.len())
}

/// Open requests past their deadline, oldest first.
///
/// # Errors
///
/// When the query fails.
pub async fn overdue() -> laravel::Result<Vec<DataSubjectRequest>> {
    DataSubjectRequest::query()
        .filter(
            DataSubjectRequest::status.eq(PENDING)
                & DataSubjectRequest::due_at.lt(Timestamp::now()),
        )
        .order_by(DataSubjectRequest::due_at.asc())
        .get()
        .await
}

/// `gdpr:dsar-overdue`: count the open requests past their deadline.
#[derive(clap::Parser)]
#[command(
    name = "gdpr:dsar-overdue",
    about = "List overdue GDPR data subject requests"
)]
pub struct OverdueCommand;

#[laravel::console::command]
impl OverdueCommand {
    async fn handle(self) -> laravel::Result<()> {
        let requests = overdue().await?;
        if requests.is_empty() {
            println!("No overdue data subject requests.");
        } else {
            for request in &requests {
                println!("#{} {} due {}", request.id, request.r#type, request.due_at);
            }
            println!("{} overdue data subject request(s).", requests.len());
        }
        Ok(())
    }
}

/// Registers the `gdpr_dsar_requests` migration and `gdpr:dsar-overdue`.
#[derive(Debug, Clone, Default)]
pub struct GdprDsarServiceProvider {
    related: Vec<(String, String)>,
}

impl GdprDsarServiceProvider {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records of the privacy model `model` whose `column` holds the subject's id belong to the
    /// subject too: `.related("Order", "user_id")`.
    #[must_use]
    pub fn related(mut self, model: impl Into<String>, column: impl Into<String>) -> Self {
        self.related.push((model.into(), column.into()));
        self
    }
}

impl ServiceProvider for GdprDsarServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.set(DsarConfig {
            deadline_months: env.get("GDPR_DSAR_DEADLINE_MONTHS").unwrap_or(1),
            extension_months: env.get("GDPR_DSAR_EXTENSION_MONTHS").unwrap_or(2),
            disk: env
                .get::<String>("GDPR_DSAR_DISK")
                .filter(|disk| !disk.is_empty()),
            directory: env
                .get("GDPR_DSAR_DIRECTORY")
                .unwrap_or_else(|| "gdpr/dsar".into()),
            related: self.related.clone(),
        });
    }

    fn register(&self, app: &mut Registrar) {
        app.migrations().add(migrations());
        app.commands().add::<OverdueCommand>();
    }
}

laravel::db::migrations!(fn migrations = "database/migrations");
