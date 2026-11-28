//! Local-only command transport. The GUI remains the sole SQLite/Keychain owner.
//! Never retry after transmitting a request: a lost reply can mean a committed write.
use crate::{
    args::Args,
    execute,
    protocol::{self, Error, Result},
};
use nd_core::Core;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::Path, sync::Arc};

pub const MAX_REQUEST: usize = 128 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
enum Reply {
    Event(Value),
    Finished(std::result::Result<Value, Error>),
}

fn transport_error() -> Error {
    Error::new(
        1,
        "IPC_OUTCOME_UNKNOWN",
        "local owner disconnected; operation may have completed; query state before retrying",
    )
}

#[cfg(unix)]
mod unix {
    use super::{
        Arc, Args, Core, Deserialize, Error, MAX_REQUEST, Path, Reply, Result, Serialize, Value,
        execute, protocol, transport_error,
    };
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
    use tokio::net::{UnixListener, UnixStream};
    use tracing::instrument::WithSubscriber;
    use zeroize::Zeroizing;

    const SOCKET: &str = "management.sock";
    const VERSION: u32 = 1;
    #[derive(Serialize, Deserialize)]
    struct Request {
        version: u32,
        args: Args,
    }

    #[derive(Serialize)]
    struct BorrowedRequest<'a> {
        version: u32,
        args: &'a Args,
    }

    async fn read_frame<T: serde::de::DeserializeOwned>(
        stream: &mut (impl AsyncRead + Unpin),
    ) -> Result<T> {
        let len = stream.read_u32().await.map_err(|_| transport_error())? as usize;
        if len > MAX_REQUEST {
            return Err(Error::input("local IPC frame exceeds limit"));
        }
        let mut bytes = Zeroizing::new(vec![0; len]);
        stream
            .read_exact(&mut bytes)
            .await
            .map_err(|_| transport_error())?;
        serde_json::from_slice(&bytes).map_err(|_| Error::input("invalid local IPC frame"))
    }
    async fn write_frame<T: Serialize>(
        stream: &mut (impl AsyncWrite + Unpin),
        value: &T,
    ) -> Result<()> {
        let bytes = Zeroizing::new(serde_json::to_vec(value).map_err(|_| Error::io())?);
        if bytes.len() > MAX_REQUEST {
            return Err(Error::input("local IPC frame exceeds limit"));
        }
        stream
            .write_u32(u32::try_from(bytes.len()).map_err(|_| Error::io())?)
            .await
            .map_err(|_| transport_error())?;
        stream
            .write_all(&bytes)
            .await
            .map_err(|_| transport_error())?;
        Ok(())
    }
    fn owner(dir: &Path) -> Result<u32> {
        let meta = std::fs::symlink_metadata(dir).map_err(|_| Error::io())?;
        if !meta.is_dir() || meta.mode() & 0o077 != 0 {
            return Err(Error::new(
                1,
                "IPC_PERMISSIONS",
                "local management directory must be private",
            ));
        }
        Ok(meta.uid())
    }
    fn peer(stream: &UnixStream, uid: u32) -> Result<()> {
        if stream.peer_cred().map_err(|_| Error::io())?.uid() != uid {
            return Err(Error::new(
                1,
                "IPC_PEER_REJECTED",
                "local management peer is not the configuration owner",
            ));
        }
        Ok(())
    }

    /// Bind only after obtaining the Store lifetime lock. This makes stale endpoint
    /// cleanup safe and eliminates a check-then-open race between GUI and CLI.
    pub fn serve(
        dir: &Path,
        core: Arc<Core>,
        changed: Arc<dyn Fn(u64) + Send + Sync>,
    ) -> Result<Server> {
        let uid = owner(dir)?;
        let path = dir.join(SOCKET);
        if path.exists() {
            let meta = std::fs::symlink_metadata(&path).map_err(|_| Error::io())?;
            if !meta.file_type().is_socket() || meta.uid() != uid {
                return Err(Error::io());
            }
            std::fs::remove_file(&path).map_err(|_| Error::io())?;
        }
        // The parent directory is 0700 before bind, so no other user can access
        // the socket even during the brief interval before chmod.
        let listener = UnixListener::bind(&path).map_err(|_| Error::io())?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|_| Error::io())?;
        let closing = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopping = closing.clone();
        let task = tokio::spawn(async move {
            let slots = Arc::new(tokio::sync::Semaphore::new(16));
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let Ok(permit) = slots.clone().try_acquire_owned() else {
                    continue;
                };
                let core = core.clone();
                let changed = changed.clone();
                let stopping = stopping.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let _ = handle(stream, uid, core, changed, stopping).await;
                });
            }
        });
        Ok(Server { task, closing })
    }

    async fn handle(
        mut stream: UnixStream,
        uid: u32,
        core: Arc<Core>,
        changed: Arc<dyn Fn(u64) + Send + Sync>,
        closing: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<()> {
        peer(&stream, uid)?;
        let request: Request =
            tokio::time::timeout(std::time::Duration::from_secs(10), read_frame(&mut stream))
                .await
                .map_err(|_| Error::io())??;
        if request.version != VERSION {
            return Err(Error::input("unsupported local IPC version"));
        }
        execute::validate(&request.args)?;
        if request.args.cwd.as_ref().is_some_and(|p| !p.is_absolute()) {
            return Err(Error::input("local IPC working directory must be absolute"));
        }
        // No GUI terminal input, filesystem input re-read, or relative output paths.
        if request
            .args
            .get("out")
            .is_some_and(|p| !Path::new(p).is_absolute())
        {
            return Err(Error::input("local IPC output path must be absolute"));
        }
        let (reader, mut writer) = stream.into_split();
        let (tx, mut rx) = tokio::sync::mpsc::channel(1024);
        let sink_tx = tx.clone();
        let sink: protocol::EventSink = Arc::new(move |value| {
            let tx = sink_tx.clone();
            Box::pin(async move { tx.send(Reply::Event(value)).await.map_err(|_| Error::io()) })
        });
        // Only the writer is cancelled on disconnect. Accepted work finishes and
        // compensates errors even if the client goes away midway through a write.
        let writer_task = tokio::spawn(async move {
            while let Some(reply) = rx.recv().await {
                write_frame(&mut writer, &reply).await?;
            }
            Ok::<(), Error>(())
        });
        let result = {
            let _gate = core.management_gate().await;
            if closing.load(std::sync::atomic::Ordering::Acquire) {
                let _ = tx
                    .send(Reply::Finished(Err(Error::new(
                        5,
                        "OWNER_SHUTTING_DOWN",
                        "local management owner is shutting down",
                    ))))
                    .await;
                return Ok(());
            }
            let result = protocol::with_events(
                sink,
                execute::execute(&request.args, Some(&core))
                    .with_subscriber(tracing::subscriber::NoSubscriber::default()),
            )
            .await;
            if execute::modifies(&request.args) {
                // Include partial failures: a batch can have committed earlier rows.
                let revision = core.mark_external_change();
                changed(revision);
            }
            result
        };
        let _ = tx.send(Reply::Finished(result)).await;
        drop(tx);
        let _ = writer_task.await;
        // Keep the read half alive until all processing has finished.
        drop(reader);
        Ok(())
    }

    pub async fn forward_at(dir: &Path, args: &Args) -> Result<Option<Result<Value>>> {
        let path = dir.join(SOCKET);
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(Error::io()),
        };
        let uid = owner(dir)?;
        if !meta.file_type().is_socket() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
            return Err(Error::new(
                1,
                "IPC_PERMISSIONS",
                "local management socket is not private or owned by this user",
            ));
        }
        let mut stream = match UnixStream::connect(&path).await {
            Ok(stream) => stream,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::NotConnected
                ) =>
            {
                return Ok(None);
            }
            Err(_) => return Err(Error::io()),
        };
        match peer(&stream, uid) {
            Ok(()) => {}
            // Listener shutdown can race peer-credential lookup. Nothing has been
            // transmitted; Store::open still arbitrates the offline fallback.
            Err(e) if e.code == "IO_ERROR" => return Ok(None),
            Err(e) => return Err(e),
        }
        // Args deliberately has no Debug implementation: it contains secret input.
        write_frame(
            &mut stream,
            &BorrowedRequest {
                version: VERSION,
                args,
            },
        )
        .await?;
        loop {
            // After transmission, even a malformed reply has an unknown outcome.
            match read_frame(&mut stream)
                .await
                .map_err(|_| transport_error())?
            {
                Reply::Event(value) => {
                    if args.has("jsonl") {
                        protocol::emit(&value)?;
                    }
                }
                Reply::Finished(result) => return Ok(Some(result)),
            }
        }
    }
    pub struct Server {
        task: tokio::task::JoinHandle<()>,
        closing: Arc<std::sync::atomic::AtomicBool>,
    }
    impl Server {
        /// Wait until the accept listener is closed; accepted work is not cancelled.
        pub async fn close(mut self) {
            self.shutdown();
            let _ = (&mut self.task).await;
        }

        pub fn shutdown(&self) {
            self.closing
                .store(true, std::sync::atomic::Ordering::Release);
            self.task.abort();
        }
    }
    impl Drop for Server {
        fn drop(&mut self) {
            self.shutdown();
            // Never unlink here: a new owner may already have rebound the endpoint.
            // The next lock holder safely removes any stale socket before binding.
        }
    }
}

#[cfg(unix)]
pub use unix::{Server, forward_at, serve};

pub async fn forward(args: &Args) -> Result<Option<Result<Value>>> {
    #[cfg(unix)]
    {
        forward_at(&nd_store::data_dir().ok_or_else(Error::io)?, args).await
    }
    #[cfg(not(unix))]
    {
        let _ = args;
        Ok(None)
    }
}
