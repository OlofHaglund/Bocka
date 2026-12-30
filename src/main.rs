//! Server entry point: loads configuration, opens the data file and serves the app.

// The home page's view type is deep (rows with nested subtask rows, TK009); the
// binary computes its layout too, so it needs the library's limit.
#![recursion_limit = "256"]

/// Stack size of the runtime's worker threads. The server-side render of the
/// home page needs more than the 2 MiB default in a debug build
/// (`design/conventions.md`, "Thread stacks").
#[cfg(feature = "ssr")]
const WORKER_STACK_BYTES: usize = 16 * 1024 * 1024;

/// Builds the Tokio runtime with larger worker stacks and runs the server.
#[cfg(feature = "ssr")]
fn main() {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(WORKER_STACK_BYTES)
        .build()
        .expect("cannot start the async runtime")
        .block_on(serve());
}

/// Loads configuration, opens the data file and serves the app (or runs a
/// command-line subcommand).
#[cfg(feature = "ssr")]
async fn serve() {
    use bocka::auth::service::AuthState;
    use bocka::{
        background,
        config::{self, Config},
        reminders,
        storage::file::Storage,
    };
    use leptos::logging::log;
    use leptos::prelude::*;

    // A missing .env is fine: in Kubernetes the variables come from Secrets.
    let _ = dotenvy::dotenv();
    let is_local = config::is_local_only(|key| std::env::var(key).ok())
        .unwrap_or_else(|err| panic!("configuration error: {err}"));
    if is_local && std::env::args().len() < 2 {
        let options = get_configuration(None).expect("invalid Leptos configuration");
        let options = options.leptos_options;
        let addr = options.site_addr;
        log!("without data: tasks stay in the browser of each visitor");
        listen(addr, bocka::router::build_local(options)).await;
        return;
    }
    let config = Config::from_env().unwrap_or_else(|err| panic!("configuration error: {err}"));

    // Subcommands (AU008) work on the existing data and never start the server.
    if let Some(command) = std::env::args().nth(1) {
        run_command(&command, &config.data_file).await;
        return;
    }

    let storage = Storage::open(&config.data_file)
        .unwrap_or_else(|err| panic!("cannot open the data file: {err}"));
    // Reminders (TK006): the VAPID key pair is made on the first start and reused afterwards.
    let vapid = reminders::keys::load_or_create(&storage)
        .await
        .unwrap_or_else(|err| panic!("cannot load the VAPID keys: {err}"));
    let push_sender = reminders::sender::WebPushSender::new(
        &vapid,
        std::env::var("VAPID_CONTACT").ok().as_deref(),
    )
    .unwrap_or_else(|err| panic!("cannot prepare web push: {err}"));
    background::spawn(storage.clone(), std::sync::Arc::new(push_sender));

    let conf = get_configuration(None).expect("invalid Leptos configuration");
    let leptos_options = conf.leptos_options;
    let addr = leptos_options.site_addr;

    let auth_state = AuthState::new(storage, config.trust_proxy)
        .unwrap_or_else(|err| panic!("cannot prepare authentication: {err}"));
    let app = bocka::router::build(auth_state, leptos_options);

    listen(addr, app).await;
}

/// Serves `app` at `addr` until the server is told to stop.
#[cfg(feature = "ssr")]
async fn listen(addr: std::net::SocketAddr, app: axum::Router) {
    use leptos::logging::log;
    use std::net::SocketAddr;
    log!("listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|err| panic!("cannot bind {addr}: {err}"));
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .expect("server error");
    log!("server stopped");
}

/// Resolves on Ctrl-C or SIGTERM. In a container the server is PID 1, which gets
/// no default SIGTERM handling, so without this a stop waits for the SIGKILL.
#[cfg(feature = "ssr")]
async fn shutdown_signal() {
    use tokio::signal;
    let ctrl_c = async {
        let _ = signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match signal::unix::signal(signal::unix::SignalKind::terminate()) {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    leptos::logging::log!("shutdown signal received, finishing open requests");
}

/// Runs a command-line subcommand instead of the server and returns; exits with
/// status 2 for an unknown command and 1 for a failed one. Only fixed texts are
/// printed, never the configuration (AU008-A4).
#[cfg(feature = "ssr")]
async fn run_command(command: &str, data_file: &std::path::Path) {
    use bocka::{auth::cli, storage::file::Storage};
    let reset = async || cli::reset_password(&Storage::open_existing(data_file)?).await;
    match command {
        "reset-password" => match reset().await {
            Ok(outcome) => println!("{}", cli::report(&outcome)),
            Err(err) => {
                eprintln!("reset failed: {err}");
                std::process::exit(1);
            }
        },
        _ => {
            eprintln!(
                "unknown command (available: reset-password); run without arguments to start the server"
            );
            std::process::exit(2);
        }
    }
}

/// The binary only exists for the server; the browser build uses `lib.rs`.
#[cfg(not(feature = "ssr"))]
pub fn main() {}
