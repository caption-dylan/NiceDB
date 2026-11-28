use nd_cli::{
    args::Args,
    execute, ipc,
    protocol::{self, Error, Result},
};
use serde_json::{Value, json};

async fn dispatch(args: Args) -> Result<Value> {
    let args = execute::prepare(args)?;
    if !execute::needs_store(&args) {
        return execute::execute(&args, None).await;
    }
    // Try the owner before taking the lock. A busy lock is retried through IPC,
    // covering GUI startup between discovery and Store::open.
    if let Some(result) = ipc::forward(&args).await? {
        return result;
    }
    match execute::open() {
        Ok(core) => execute::execute(&args, Some(&core)).await,
        Err(e) if e.exit == 5 => {
            for _ in 0..40 {
                if let Some(result) = ipc::forward(&args).await? {
                    return result;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            Err(e)
        }
        Err(e) => Err(e),
    }
}

#[tokio::main]
async fn main() {
    // Do not install a tracing subscriber: dependencies may include credential-bearing errors.
    // Native/driver panic messages are untrusted too; never print their payloads.
    std::panic::set_hook(Box::new(|_| {
        eprintln!("nicedb-cli: internal failure; details suppressed");
    }));
    let raw: Vec<_> = std::env::args_os().skip(1).collect();
    let json = raw.iter().any(|s| s == "--json");
    let jsonl = raw.iter().any(|s| s == "--jsonl");
    let parsed = raw
        .into_iter()
        .map(|s| {
            s.into_string()
                .map_err(|_| Error::input("arguments must be valid UTF-8"))
        })
        .collect::<Result<Vec<String>>>()
        .and_then(Args::parse);
    let result = match parsed {
        Ok(args) => dispatch(args).await,
        Err(e) => Err(e),
    };
    let status = match result {
        Ok(data) => {
            if jsonl {
                if protocol::event("completed", true, data).await.is_err() {
                    std::process::exit(1);
                }
            } else if json {
                if protocol::emit(&protocol::envelope(true, "OK", "completed", data)).is_err() {
                    std::process::exit(1);
                }
            } else if let Some(help) = data.get("help").and_then(Value::as_str) {
                print!("{help}");
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&data).unwrap_or_default()
                );
            }
            0
        }
        Err(e) => {
            if jsonl {
                let mut value = protocol::envelope(false, &e.code, &e.message, e.data);
                value["event"] = json!("completed");
                let _ = protocol::emit(&value);
            } else if json {
                let _ = protocol::emit(&protocol::envelope(false, &e.code, &e.message, e.data));
            } else {
                eprintln!("{}: {}", e.code, e.message);
                if !e.data.is_null() {
                    println!("{}", e.data);
                }
            }
            e.exit
        }
    };
    std::process::exit(status);
}
