//! Every endpoint that changes something checks the `Origin` (AU003-A4,
//! `design/conventions.md`): a scan of the source, compared with the server functions
//! that are really registered, so a new function fails here until it starts with a
//! guard or is listed in [`READ_ONLY`]. That the guards refuse a foreign `Origin` is
//! tested over HTTP per function.

use std::path::Path;

/// The server functions that change nothing the caller controls, so they need no
/// `Origin` check; they must start with one of [`READ_STARTS`].
const READ_ONLY: [&str; 15] = [
    "due_reminders",
    "get_event",
    "get_tag_usage",
    "get_task_detail",
    "get_view",
    "list_completed",
    "list_old_events",
    "list_parent_candidates",
    "list_recurring_tasks",
    "list_task_choices",
    "list_tasks",
    "list_templates",
    "list_timers",
    "push_public_key",
    "search_tags",
];

/// The first statement of a read-only function. The `ask` functions run a call on data that
/// it can't change.
const READ_STARTS: [&str; 3] = [
    "let caller = http::read_caller().await?;",
    "crate::tasks::http::ask(",
    "crate::tasks::http::ask_from_page(",
];

/// The accepted first statements of a state-changing function. Each one calls
/// `check_origin` and stops when it fails.
const GUARD_STARTS: [&str; 4] = [
    "match http::guard().await { Ok(",
    "let caller = http::begin_api().await?;",
    "crate::tasks::http::change(",
    "crate::tasks::http::submit(",
];

/// The start of the functions named in [`GUARD_STARTS`] and [`READ_STARTS`] that run a call.
const RUNNERS: [(&str, &str); 4] = [
    ("change", "let caller = begin_api().await?;"),
    (
        "submit",
        "let view = View::parse(call.view()); let Some(caller) = begin::<C>(&view).await else { \
         return Ok(()); };",
    ),
    ("ask", "let caller = read_caller().await?;"),
    ("ask_from_page", "let caller = read_caller().await?;"),
];

/// The axum routes that are not a plain `get(handler)`, and the text their handler
/// has to start with.
const OTHER_ROUTES: [(&str, &str, &str); 1] = [(
    "/settings/restore",
    "async fn restore(",
    "let headers = req.headers().clone(); if let Err(e) = request::check_origin(&headers) {",
)];

/// The source on one line: no `//` comments, every run of white space is one space.
fn flatten(source: &str) -> String {
    source
        .lines()
        .map(|line| match line.trim_start().starts_with("//") {
            true => "",
            false => line.split(" // ").next().unwrap_or(""),
        })
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Every `#[server]` function in flattened source: its name and its body (with
/// everything after it) without the leading `use` lines.
fn server_functions(flat: &str) -> Vec<(&str, &str)> {
    flat.split("#[server")
        .skip(1)
        .map(|rest| {
            let (_, rest) = rest.split_once("fn ").expect("a function after #[server]");
            let (name, _) = rest.split_once('(').expect("a parameter list");
            let (_, mut body) = rest.split_once("{ ").expect("a body");
            while body.starts_with("use ") {
                body = body.split_once("; ").expect("an end of the use line").1;
            }
            (name, body)
        })
        .collect()
}

/// What is wrong with the server function, if anything.
fn problem(name: &str, body: &str) -> Option<String> {
    if READ_ONLY.contains(&name) {
        let reads = READ_STARTS.iter().any(|start| body.starts_with(start));
        return (!reads)
            .then(|| format!("`{name}` is in READ_ONLY but starts with none of {READ_STARTS:#?}"));
    }
    let guarded = GUARD_STARTS.iter().any(|start| body.starts_with(start));
    (!guarded).then(|| {
        format!(
            "`{name}` has no Origin check. If it changes anything, start it with one of \
             {GUARD_STARTS:#?} (only `use` lines may come before). If it only reads, start \
             it with one of {READ_STARTS:#?} and add it to READ_ONLY in {}",
            file!()
        )
    })
}

/// Path and handler of every `.route(…)` in flattened source that is not a plain
/// `get(handler)`.
fn other_routes(flat: &str) -> Vec<String> {
    let mut found = Vec::new();
    for rest in flat.split(".route(").skip(1) {
        let mut depth = 1;
        let end = rest
            .find(|c| {
                depth += match c {
                    '(' => 1,
                    ')' => -1,
                    _ => 0,
                };
                depth == 0
            })
            .expect("a closing parenthesis");
        let (path, handler) = rest[..end].split_once(',').expect("path and handler");
        let plain_get = handler
            .trim()
            .strip_prefix("get(")
            .and_then(|h| h.strip_suffix(')'))
            .is_some_and(|h| h.chars().all(|c| c.is_alphanumeric() || "_:".contains(c)));
        if !plain_get {
            found.push(path.trim().trim_matches('"').to_owned());
        }
    }
    found
}

/// Adds the flattened text of every Rust file under `dir`, tests excluded.
fn read_sources(dir: &Path, into: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.file_stem().is_some_and(|stem| stem == "tests") {
            continue;
        }
        if path.is_dir() {
            read_sources(&path, into);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            into.push(flatten(&std::fs::read_to_string(&path).unwrap()));
        }
    }
}

/// The flattened production sources.
fn sources() -> Vec<String> {
    let mut files = Vec::new();
    read_sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    files
}

/// Every registered server function is found in the source, and is guarded or on the
/// read-only list.
#[test]
fn every_server_function_checks_the_origin_or_is_read_only() {
    let files = sources();
    let functions: Vec<_> = files.iter().flat_map(|f| server_functions(f)).collect();
    let problems: Vec<String> = functions
        .iter()
        .filter_map(|(name, body)| problem(name, body))
        .collect();
    assert!(problems.is_empty(), "{}", problems.join("\n\n"));

    // A path is `/api/<name><hash in digits>`.
    let mut registered: Vec<String> = leptos::server_fn::axum::server_fn_paths()
        .map(|(path, _)| {
            path.trim_start_matches("/api/")
                .trim_end_matches(|c: char| c.is_ascii_digit())
                .to_owned()
        })
        .collect();
    let mut scanned: Vec<&str> = functions.iter().map(|(name, _)| *name).collect();
    registered.sort();
    scanned.sort();
    assert_eq!(
        scanned, registered,
        "the scan (left) missed or invented a registered server function (right): write it \
         as a plain `#[server]` function outside the tests, or extend the scan"
    );
    for name in READ_ONLY {
        assert!(
            scanned.contains(&name),
            "`{name}` no longer exists: remove it from READ_ONLY"
        );
    }
}

/// The functions that run a call check it first.
#[test]
fn the_runners_start_with_their_check() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tasks/http.rs");
    let source = flatten(&std::fs::read_to_string(source).unwrap());
    for (name, start) in RUNNERS {
        let signature = format!("pub async fn {name}<C"); // not the method of `Caller`
        let (_, rest) = source.split_once(&signature).unwrap();
        let (_, body) = rest.split_once("{ ").unwrap();
        assert!(body.starts_with(start), "{name} must start with `{start}`");
    }
}

/// Every axum route other than a plain `get(handler)` is listed, and its handler
/// starts with the `Origin` check.
#[test]
fn every_other_route_checks_the_origin() {
    let files = sources();
    let found: Vec<String> = files.iter().flat_map(|f| other_routes(f)).collect();
    assert_eq!(
        found,
        OTHER_ROUTES.map(|(path, ..)| path),
        "a route that is not a plain `get(handler)` must check the Origin first and be listed \
         in OTHER_ROUTES"
    );
    for (path, signature, start) in OTHER_ROUTES {
        let handler = files
            .iter()
            // The file with the route: another one may have a function of that name.
            .filter(|f| f.contains(&format!("\"{path}\"")))
            .find_map(|f| f.split_once(signature))
            .unwrap()
            .1;
        let (_, body) = handler.split_once("{ ").unwrap();
        assert!(body.starts_with(start), "{path} must start with `{start}`");
    }
}

/// The check can fail: unguarded, late-guarded, ignored and wrongly listed functions
/// are reported, guarded ones are not.
#[test]
fn the_checker_reports_unguarded_functions() {
    let check = |name: &str, body: &str| {
        let source = format!(
            "#[server]\n/// Docs.\npub async fn {name}(\n    id: String, // the id\n) \
             -> Result<(), ServerFnError> {{\n    use crate::{{a, tasks::http}};\n    \
             // http::begin_api() in a comment\n    {body}\n    Ok(())\n}}\n"
        );
        let flat = flatten(&source);
        let functions = server_functions(&flat);
        assert_eq!(functions.len(), 1, "{flat}");
        assert_eq!(functions[0].0, name);
        problem(functions[0].0, functions[0].1)
    };
    for good in [
        "let caller = http::begin_api().await?;\n store::wipe().await;",
        "match http::guard().await {\n Ok(g) => {} Err(e) => {} }",
        "crate::tasks::http::change(Wipe { id }).await",
        "crate::tasks::http::submit(Wipe { id }).await",
    ] {
        assert_eq!(check("wipe", good), None, "{good}");
    }
    for bad in [
        "store::wipe().await;",
        "store::wipe().await;\n let caller = http::begin_api().await?;",
        "let caller = http::read_caller().await?;\n store::wipe().await;",
        "let _ = http::begin_api().await;\n store::wipe().await;",
        "let _ = http::guard().await;",
        "crate::tasks::http::ask(Wipe { id }).await",
        "",
    ] {
        let message = check("wipe", bad).unwrap_or_else(|| panic!("not reported: {bad}"));
        assert!(message.contains("`wipe` has no Origin check"), "{message}");
    }
    for start in READ_STARTS {
        assert_eq!(check("list_tasks", start), None);
    }
    assert!(
        check(
            "list_tasks",
            "crate::tasks::http::change(ListTasks { view })"
        )
        .is_some()
    );
    assert!(check("list_tasks", "list::all().await;").is_some());
}

/// The route scan reports everything but a plain `get(handler)`.
#[test]
fn the_route_scan_reports_other_methods() {
    let flat = flatten(
        "Router::new().route(\"/a\", get(a)).route(\"/b\", post(b))\n.route(\n\"/c\",\n\
         get(c).delete(d),\n).route(\"/d\", any(d).layer(x(1)))",
    );
    assert_eq!(other_routes(&flat), ["/b", "/c", "/d"]);
}
