//! Server entry point: loads configuration, prepares the database and serves the app.

#[cfg(feature = "ssr")]
#[tokio::main]
async fn main() {
    use axum::Router;
    use leptos::logging::log;
    use leptos::prelude::*;
    use leptos_axum::{LeptosRoutes, generate_route_list};
    use todo_list::app::{App, shell};
    use todo_list::{config::Config, db, health};

    // A missing .env is fine: in Kubernetes the variables come from Secrets.
    let _ = dotenvy::dotenv();
    let config = Config::from_env().unwrap_or_else(|err| panic!("configuration error: {err}"));

    let pool = db::connect(&config.database_url)
        .await
        .unwrap_or_else(|err| panic!("cannot connect to the database: {err}"));
    db::migrate(&pool)
        .await
        .unwrap_or_else(|err| panic!("database migration failed: {err}"));

    let conf = get_configuration(None).expect("invalid Leptos configuration");
    let leptos_options = conf.leptos_options;
    let addr = leptos_options.site_addr;
    let routes = generate_route_list(App);

    // The pool is provided as context so future server functions can use it.
    let context_pool = pool.clone();
    let app = Router::new()
        .leptos_routes_with_context(
            &leptos_options,
            routes,
            move || provide_context(context_pool.clone()),
            {
                let leptos_options = leptos_options.clone();
                move || shell(leptos_options.clone())
            },
        )
        .fallback(leptos_axum::file_and_error_handler(shell))
        .with_state(leptos_options)
        .merge(health::router(pool));

    log!("listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|err| panic!("cannot bind {addr}: {err}"));
    axum::serve(listener, app.into_make_service())
        .await
        .expect("server error");
}

/// The binary only exists for the server; the browser build uses `lib.rs`.
#[cfg(not(feature = "ssr"))]
pub fn main() {}
