//! Server entry point: loads configuration, prepares the database and serves the app.

// The home page's view type is deep (rows with nested subtask rows, TK009); the
// binary computes its layout too, so it needs the library's limit.
#![recursion_limit = "256"]

/// Largest request body accepted; forms here are a few hundred bytes.
#[cfg(feature = "ssr")]
const BODY_LIMIT_BYTES: usize = 16 * 1024;

/// Stack size of the runtime's worker threads. The server-side render of the
/// home page needs more than the 2 MiB default in a debug build (GAP-59).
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

/// Loads configuration, prepares the database and serves the app (or runs a
/// command-line subcommand).
#[cfg(feature = "ssr")]
async fn serve() {
    use axum::{Router, extract::DefaultBodyLimit, middleware::from_fn_with_state};
    use bocka::app::{App, shell};
    use bocka::auth::{middleware::session_layer, service::AuthState};
    use bocka::{config::Config, db, health, reminders};
    use leptos::logging::log;
    use leptos::prelude::*;
    use leptos_axum::{LeptosRoutes, generate_route_list};
    use std::net::SocketAddr;

    // A missing .env is fine: in Kubernetes the variables come from Secrets.
    let _ = dotenvy::dotenv();
    let config = Config::from_env().unwrap_or_else(|err| panic!("configuration error: {err}"));

    let pool = db::connect(&config.database_url)
        .await
        .unwrap_or_else(|err| panic!("cannot connect to the database: {err}"));

    // Subcommands (AU008) run against the existing schema and never start the server.
    if let Some(command) = std::env::args().nth(1) {
        run_command(&command, &pool).await;
        return;
    }
    db::migrate(&pool)
        .await
        .unwrap_or_else(|err| panic!("database migration failed: {err}"));

    bocka::tasks::timezone::load(&pool)
        .await
        .unwrap_or_else(|err| panic!("cannot load time zone names: {err}"));

    // Reminders (TK006): the VAPID key pair is generated on the first start and reused
    // afterwards; the scheduler sends due reminders every 30 seconds.
    let vapid = reminders::keys::load_or_create(&pool)
        .await
        .unwrap_or_else(|err| panic!("cannot load the VAPID keys: {err}"));
    let push_sender = reminders::sender::WebPushSender::new(
        &vapid,
        std::env::var("VAPID_CONTACT").ok().as_deref(),
    )
    .unwrap_or_else(|err| panic!("cannot prepare web push: {err}"));
    reminders::scheduler::spawn(pool.clone(), std::sync::Arc::new(push_sender));

    let conf = get_configuration(None).expect("invalid Leptos configuration");
    let leptos_options = conf.leptos_options;
    let addr = leptos_options.site_addr;
    let routes = generate_route_list(App);

    // Server functions get the pool, hashing service and proxy setting as context.
    let auth_state = AuthState::new(pool.clone(), config.trust_proxy)
        .unwrap_or_else(|err| panic!("cannot prepare authentication: {err}"));
    let context_state = auth_state.clone();
    let app = Router::new()
        .leptos_routes_with_context(
            &leptos_options,
            routes,
            move || {
                provide_context(context_state.clone());
            },
            {
                let leptos_options = leptos_options.clone();
                move || shell(leptos_options.clone())
            },
        )
        // The scripts and WebAssembly: unlike the fallback, this service answers 304
        // when the browser's copy is current (`security_headers::layer`).
        .route_service(
            &leptos_axum::site_pkg_dir_service_route_path(&leptos_options),
            leptos_axum::site_pkg_dir_service(&leptos_options),
        )
        .fallback(leptos_axum::file_and_error_handler(shell))
        .with_state(leptos_options)
        .layer(DefaultBodyLimit::max(BODY_LIMIT_BYTES))
        // Backup download and restore upload (APP001, APP002): merged after the
        // 16 KB limit so only the restore route has its own, larger one.
        .merge(bocka::backup::router(auth_state.clone()))
        .layer(from_fn_with_state(auth_state, session_layer))
        .merge(health::router(pool))
        // Outermost: every response, including static files and `/healthz`.
        .layer(axum::middleware::from_fn(bocka::security_headers::layer));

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
async fn run_command(command: &str, pool: &sqlx::PgPool) {
    use bocka::auth::cli;
    match command {
        "reset-password" => match cli::reset_password(pool).await {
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
