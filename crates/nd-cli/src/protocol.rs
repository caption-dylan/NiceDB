use serde_json::{Value, json};
use std::io::{self, Write};

pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Error {
    pub exit: i32,
    pub code: String,
    pub message: Box<str>,
    pub data: Value,
}
impl Error {
    pub fn new(exit: i32, code: &'static str, message: &'static str) -> Self {
        Self {
            exit,
            code: code.into(),
            message: message.into(),
            data: Value::Null,
        }
    }
    pub fn input(message: &'static str) -> Self {
        Self::new(2, "INVALID_INPUT", message)
    }
    pub fn missing() -> Self {
        Self::new(3, "NOT_FOUND", "selected ID does not exist")
    }
    pub fn conflict() -> Self {
        Self::new(
            4,
            "CONFLICT",
            "duplicate or ambiguous connection; select an ID or a conflict strategy",
        )
    }
    pub fn io() -> Self {
        Self::new(1, "IO_ERROR", "file or terminal I/O failed")
    }
}
impl From<nd_core::CoreError> for Error {
    fn from(e: nd_core::CoreError) -> Self {
        use nd_core::CoreError as C;
        match e {
            C::ConfigurationChanged => Self::new(
                4,
                "CONFIGURATION_CHANGED",
                "configuration changed; reload before saving",
            ),
            C::Compensation => Self::new(
                8,
                "RECOVERY_REQUIRED",
                "credential compensation failed; manual recovery required",
            ),
            C::NotFound(_) => Self::missing(),
            C::NeedsConfirmation | C::NameMismatch => Self::new(
                6,
                "CONFIRMATION_REQUIRED",
                "production downgrade requires --confirm with the original connection name",
            ),
            C::Secrets(_) | C::NoKeyring | C::KeychainFull => {
                Self::new(6, "KEYCHAIN_ERROR", "system credential operation failed")
            }
            C::Package(_) => Self::new(
                2,
                "PACKAGE_ERROR",
                "invalid/unsupported package, extension or passphrase",
            ),
            C::Driver(nd_driver::DriverError::Auth { .. }) => {
                Self::new(7, "AUTH_FAILED", "database authentication failed")
            }
            C::Driver(nd_driver::DriverError::Tls { .. }) => Self::new(
                7,
                "TLS_FAILED",
                "TLS verification or negotiation failed; no security downgrade attempted",
            ),
            C::Driver(_) => Self::new(
                7,
                "CONNECTION_FAILED",
                "database connection or initialization failed; check endpoint, driver dependencies and TLS settings",
            ),
            C::Tunnel(_) => Self::new(
                7,
                "ROUTE_FAILED",
                "SSH/proxy route failed; check credentials and trusted host keys in GUI",
            ),
            C::Init(_) => Self::new(
                7,
                "INITIALIZATION_FAILED",
                "configured session initialization failed",
            ),
            C::Busy => Self::new(5, "BUSY", "resource is in use"),
            C::Variable(_) => Self::input("workspace variable resolution failed"),
            _ => Self::new(1, "OPERATION_FAILED", "NiceDB operation failed"),
        }
    }
}
impl From<nd_store::Error> for Error {
    fn from(e: nd_store::Error) -> Self {
        match e {
            nd_store::Error::Busy => Self::new(
                5,
                "CONFIG_BUSY",
                "configuration is in use; use an updated GUI with local IPC, or wait for other processes",
            ),
            nd_store::Error::Missing(_) => Self::missing(),
            _ => Self::new(1, "STORE_ERROR", "configuration store operation failed"),
        }
    }
}
pub fn envelope(success: bool, code: &str, message: &str, data: Value) -> Value {
    json!({"protocolVersion":1,"success":success,"code":code,"message":message,"data":data})
}
pub fn emit(value: &Value) -> Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, value).map_err(|_| Error::io())?;
    writeln!(out)
        .and_then(|()| out.flush())
        .map_err(|_| Error::io())
}
pub async fn event(kind: &str, success: bool, data: Value) -> Result<()> {
    let mut value = envelope(success, if success { "OK" } else { "FAILED" }, "", data);
    value["event"] = json!(kind);
    if let Ok(sink) = EVENTS.try_with(std::clone::Clone::clone) {
        sink(value).await
    } else {
        emit(&value)
    }
}

pub type EventSink = std::sync::Arc<
    dyn Fn(Value) -> futures_util::future::BoxFuture<'static, Result<()>> + Send + Sync,
>;
tokio::task_local! { static EVENTS: EventSink; }

pub async fn with_events<T>(sink: EventSink, future: impl std::future::Future<Output = T>) -> T {
    EVENTS.scope(sink, future).await
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for Error {}
