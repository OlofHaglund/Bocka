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

/// The first statement of a read-only function that does the work itself.
const READ_STARTS: [&str; 1] = ["let caller = http::read_caller().await?;"];

/// What must not be in such a function: it would change data without an `Origin` check. (A
/// missing key pair is made by `push_public_key`; the caller has no influence on it.)
const WRITES: [&str; 4] = [".change(", ".write(", "book::change", "http::change"];

/// The accepted first statements of a state-changing function that does the work itself.
/// Each one calls `check_origin` and stops when it fails.
const GUARD_STARTS: [&str; 2] = [
    "match http::guard().await { Ok(",
    "let caller = http::begin_api().await?;",
];

/// The functions that run a call for a read-only function, with the protocol that belongs to
/// them. The call gets data that it can't change (`Ask::ask` takes `&Book`).
const READ_RUNNERS: [(&str, &str); 2] = [("ask", "Asks"), ("ask_from_page", "Asks")];

/// The same for a state-changing function.
const GUARD_RUNNERS: [(&str, &str); 2] = [("change", "Changes"), ("submit", "Submits")];

/// How the functions of `src/tasks/http.rs` on the way to the check start: [`GUARD_RUNNERS`] and
/// [`READ_RUNNERS`], and what they call, down to `auth::http::guard`.
const CHECKS: [(&str, &str); 7] = [
    ("change<C", "let caller = begin_api().await?;"),
    (
        "submit<C",
        "let view = View::parse(call.view()); let Some(caller) = begin::<C>(&view).await else { \
         return Ok(false); };",
    ),
    ("ask<C", "let caller = read_caller().await?;"),
    ("ask_from_page<C", "let caller = read_caller().await?;"),
    ("begin_api(", "caller().await.map_err(reject) }"),
    (
        "begin<C",
        "match caller().await { Ok(caller) => Some(caller), Err(",
    ),
    ("caller(", "let g = auth_http::guard().await?;"),
];

/// The axum routes that are not a plain `get(handler)`, and the text their handler
/// has to start with.
const OTHER_ROUTES: [(&str, &str, &str); 2] = [
    (
        "/settings/restore",
        "async fn restore(",
        "let headers = req.headers().clone(); if let Err(e) = request::check_origin(&headers) {",
    ),
    (
        "/sync",
        "async fn sync(",
        "if let Err(e) = request::check_origin(&headers) {",
    ),
];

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

/// A `#[server]` function in flattened source.
struct ServerFunction<'a> {
    /// What stands in the brackets after `server`, such as the protocol.
    options: &'a str,
    /// Its name.
    name: &'a str,
    /// Its body without the braces and the leading `use` lines.
    body: &'a str,
}

/// The part of `rest` before the `close` that belongs to an already read `open`. Brackets in
/// texts count too; no server function has an odd one.
fn enclosed(rest: &str, open: char, close: char) -> &str {
    let mut depth = 1;
    let end = rest.find(|c| {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
        }
        depth == 0
    });
    &rest[..end.expect("a closing bracket")]
}

/// Every `#[server]` function in flattened source.
fn server_functions(flat: &str) -> Vec<ServerFunction<'_>> {
    flat.split("#[server")
        .skip(1)
        .map(|rest| {
            let (options, rest) = rest.split_once(']').expect("an end of the attribute");
            let (_, rest) = rest.split_once("fn ").expect("a function after #[server]");
            let (name, _) = rest.split_once('(').expect("a parameter list");
            let (_, rest) = rest.split_once('{').expect("a body");
            let mut body = enclosed(rest, '{', '}').trim();
            while body.starts_with("use ") {
                body = body
                    .split_once(';')
                    .expect("an end of the use line")
                    .1
                    .trim_start();
            }
            ServerFunction {
                options,
                name,
                body,
            }
        })
        .collect()
}

/// Whether the function does nothing but give one call to one of the `runners`, and has the
/// protocol that belongs to it. Something before or after it, or an `await` in its argument
/// (which would run before the check), is not accepted.
fn only_runs(function: &ServerFunction<'_>, runners: &[(&str, &str)]) -> bool {
    runners.iter().any(|(runner, protocol)| {
        let start = format!("crate::tasks::http::{runner}(");
        let Some(rest) = function.body.strip_prefix(&start) else {
            return false;
        };
        let argument = enclosed(rest, '(', ')');
        rest[argument.len()..].replace(' ', "") == ").await"
            && ![".await", "block_on", "spawn"]
                .iter()
                .any(|text| argument.contains(text))
            && function.options == format!("(protocol = crate::tasks::calls::{protocol})")
    })
}

/// What is wrong with the server function, if anything.
fn problem(function: &ServerFunction<'_>) -> Option<String> {
    let ServerFunction { name, body, .. } = function;
    let starts = |with: &[&str]| with.iter().any(|start| body.starts_with(start));
    if READ_ONLY.contains(name) {
        let reads = starts(&READ_STARTS) && !WRITES.iter().any(|write| body.contains(write));
        return (!reads && !only_runs(function, &READ_RUNNERS)).then(|| {
            format!(
                "`{name}` is in READ_ONLY but starts with none of {READ_STARTS:#?}, or has one \
                 of {WRITES:#?}, or is not only a call of one of {READ_RUNNERS:#?} with that \
                 protocol"
            )
        });
    }
    (!starts(&GUARD_STARTS) && !only_runs(function, &GUARD_RUNNERS)).then(|| {
        format!(
            "`{name}` has no Origin check. If it changes anything, start it with one of \
             {GUARD_STARTS:#?} (only `use` lines may come before), or let it be only a call of \
             one of {GUARD_RUNNERS:#?} in `crate::tasks::http`, with that protocol. If it only \
             reads, use {READ_STARTS:#?} or {READ_RUNNERS:#?} and add it to READ_ONLY in {}",
            file!()
        )
    })
}

/// Path and handler of every `.route(…)` in flattened source that is not a plain
/// `get(handler)`.
fn other_routes(flat: &str) -> Vec<String> {
    let mut found = Vec::new();
    for rest in flat.split(".route(").skip(1) {
        let route = enclosed(rest, '(', ')');
        let (path, handler) = route.split_once(',').expect("path and handler");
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
    let problems: Vec<String> = functions.iter().filter_map(problem).collect();
    assert!(problems.is_empty(), "{}", problems.join("\n\n"));

    // A path is `/api/<name><hash in digits>`.
    let mut registered: Vec<String> = leptos::server_fn::axum::server_fn_paths()
        .map(|(path, _)| {
            path.trim_start_matches("/api/")
                .trim_end_matches(|c: char| c.is_ascii_digit())
                .to_owned()
        })
        .collect();
    let mut scanned: Vec<&str> = functions.iter().map(|f| f.name).collect();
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

/// The functions of a flattened `src/tasks/http.rs` that don't start with their check, or
/// that are there more than once.
fn wrong_checks(source: &str) -> Vec<&'static str> {
    let is_wrong = |(signature, start): &(&'static str, &str)| {
        // `async fn`: a method of `Caller` has other parameters.
        let found: Vec<&str> = source.split(&format!("async fn {signature}")).collect();
        let body = |rest: &&str| {
            let rest = rest.split_once('{');
            rest.is_some_and(|(_, body)| body.trim_start().starts_with(start))
        };
        found.len() != 2 || !body(&found[1])
    };
    let wrong = CHECKS.iter().filter(|check| is_wrong(check));
    wrong.map(|(signature, _)| *signature).collect()
}

/// Every step from a server function to `check_origin` comes first: the functions that run a
/// call, what they call, and `guard` itself, which gives nothing back before the check.
#[test]
fn the_runners_start_with_their_check() {
    let read = |file: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(file);
        flatten(&std::fs::read_to_string(path).unwrap())
    };
    let source = read("tasks/http.rs");
    assert_eq!(wrong_checks(&source), [""; 0]);
    let guard = read("auth/http.rs");
    let (_, guard) = guard.split_once("pub async fn guard() ").unwrap();
    let guard = enclosed(guard.split_once('{').unwrap().1, '{', '}');
    let (before, after) = guard.split_once("request::check_origin(&headers)").unwrap();
    assert!(!before.contains("Ok(Guarded") && !before.contains("return"));
    // Its error is given back at once.
    assert!(after.contains("})?; Ok(Guarded {"), "{after}");

    // It can fail: each check is left out, or something comes before it.
    for (signature, start) in CHECKS {
        let without = source.replace(&format!("{{ {start}"), "{ let caller = anybody().await;");
        assert!(wrong_checks(&without).contains(&signature), "{signature}");
        let late = source.replace(&format!("{{ {start}"), &format!("{{ wipe().await; {start}"));
        assert!(wrong_checks(&late).contains(&signature), "{signature}");
    }
}

/// A call that only reads can't get data that it could change.
#[test]
fn an_ask_gets_data_that_it_cannot_change() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tasks/calls.rs");
    let source = flatten(&std::fs::read_to_string(source).unwrap());
    let ask =
        "pub trait Ask<O> { fn ask(self, book: &Book, now: Moment<'_>) -> Result<O, TaskError>; }";
    assert!(source.contains(ask));
    for file in sources() {
        let mut rest = file.as_str();
        while let Some((_, body)) = rest.split_once("fn ask(self, ") {
            let (_, body) = body.split_once('{').unwrap_or_default();
            let body = enclosed(&format!("{body}}}"), '{', '}').to_owned();
            for way_out in [
                "Storage",
                "storage",
                "unsafe",
                "spawn",
                "clone()",
                "borrow_mut",
            ] {
                assert!(!body.contains(way_out), "an `ask` with {way_out}: {body}");
            }
            rest = rest.split_once("fn ask(self, ").unwrap().1;
        }
    }
}

/// Every axum route other than a plain `get(handler)` is listed, and its handler
/// starts with the `Origin` check.
#[test]
fn every_other_route_checks_the_origin() {
    let files = sources();
    let mut found: Vec<String> = files.iter().flat_map(|f| other_routes(f)).collect();
    // The order of the files in a folder is not fixed.
    found.sort();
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

/// The problem that is found in a server function with these options and this body.
fn check(name: &str, options: &str, body: &str) -> Option<String> {
    let source = format!(
        "#[server{options}]\n/// Docs.\npub async fn {name}(\n    id: String, // the id\n) \
         -> Result<(), ServerFnError> {{\n    use crate::{{a, tasks::http}};\n    \
         // http::begin_api() in a comment\n    {body}\n}}\n\nimpl Other {{\n    \
         fn change() {{ http::begin_api().await?; }}\n}}\n"
    );
    let flat = flatten(&source);
    let functions = server_functions(&flat);
    assert_eq!(functions.len(), 1, "{flat}");
    assert_eq!(functions[0].name, name);
    problem(&functions[0])
}

/// The option for one of the protocols of the calls.
fn protocol(name: &str) -> String {
    format!("(protocol = crate::tasks::calls::{name})")
}

/// The check can fail: unguarded, late-guarded, ignored and wrongly listed functions
/// are reported, guarded ones are not.
#[test]
fn the_checker_reports_unguarded_functions() {
    for good in [
        "let caller = http::begin_api().await?;\n store::wipe().await;",
        "match http::guard().await {\n Ok(g) => {} Err(e) => {} }",
    ] {
        assert_eq!(check("wipe", "", good), None, "{good}");
    }
    for bad in [
        "store::wipe().await;",
        "store::wipe().await;\n let caller = http::begin_api().await?;",
        "let caller = http::read_caller().await?;\n store::wipe().await;",
        "let _ = http::begin_api().await;\n store::wipe().await;",
        "let _ = http::guard().await;",
        "",
    ] {
        let message = check("wipe", "", bad).unwrap_or_else(|| panic!("not reported: {bad}"));
        assert!(message.contains("`wipe` has no Origin check"), "{message}");
    }
    let reads = "let caller = http::read_caller().await?;\n Ok(caller.read(list).await)";
    assert_eq!(check("list_tasks", "", reads), None);
    // Listed as read-only, but it changes something.
    for bad in [
        "list::all().await;",
        "let caller = http::read_caller().await?;\n caller.change(wipe).await",
        "let caller = http::read_caller().await?;\n caller.state.storage.write(wipe).await",
        "let caller = http::read_caller().await?;\n crate::tasks::http::change(Wipe {}).await",
    ] {
        assert!(
            check("list_tasks", "", bad).is_some(),
            "not reported: {bad}"
        );
    }
}

/// The same for functions that give a call to a runner: only that, awaited, and with the
/// protocol that belongs to it. On a device the protocol decides alone what is run.
#[test]
fn the_checker_reports_wrong_calls() {
    for (options, good) in [
        ("Changes", "crate::tasks::http::change(Wipe { id }).await"),
        (
            "Changes",
            "crate::tasks::http::change(Wipe {\n id: id.max(f(1)),\n})\n.await",
        ),
        ("Submits", "crate::tasks::http::submit(Wipe { id }).await"),
    ] {
        assert_eq!(check("wipe", &protocol(options), good), None, "{good}");
    }
    for (options, bad) in [
        // Changes something, but takes the way without an `Origin` check.
        ("Asks", "crate::tasks::http::ask(Wipe { id }).await"),
        (
            "Asks",
            "crate::tasks::http::ask_from_page(Wipe { id }).await",
        ),
        ("Changes", "crate::tasks::http::ask(Wipe { id }).await"),
        // The check runs too late or never.
        (
            "Changes",
            "crate::tasks::http::change(Wipe { id: store::wipe().await }).await",
        ),
        (
            "Changes",
            "crate::tasks::http::change(Wipe { id: block_on(wipe()) }).await",
        ),
        (
            "Changes",
            "crate::tasks::http::change(Wipe { id });\n store::wipe().await",
        ),
        (
            "Changes",
            "crate::tasks::http::change(Wipe { id }).await.ok();\n wipe().await",
        ),
        (
            "Changes",
            "store::wipe().await;\n crate::tasks::http::change(Wipe { id }).await",
        ),
        // Another function of that name.
        ("Changes", "http::change(Wipe { id }).await"),
        (
            "Changes",
            "crate::tasks::http::change_all(Wipe { id }).await",
        ),
        // Without the right protocol.
        ("Asks", "crate::tasks::http::change(Wipe { id }).await"),
        ("Submits", "crate::tasks::http::change(Wipe { id }).await"),
    ] {
        let message = check("wipe", &protocol(options), bad);
        let message = message.unwrap_or_else(|| panic!("not reported: {options} {bad}"));
        assert!(message.contains("`wipe` has no Origin check"), "{message}");
    }
    let change = "crate::tasks::http::change(Wipe { id }).await";
    assert!(check("wipe", "", change).is_some());

    for runner in ["ask", "ask_from_page"] {
        let good = format!("crate::tasks::http::{runner}(ListTasks {{ view }}).await");
        assert_eq!(check("list_tasks", &protocol("Asks"), &good), None);
        assert!(check("list_tasks", &protocol("Changes"), &good).is_some());
        let more = format!("let list = {good};\n store::wipe().await");
        assert!(check("list_tasks", &protocol("Asks"), &more).is_some());
        let more = format!("{good}?;\n store::wipe().await");
        assert!(check("list_tasks", &protocol("Asks"), &more).is_some());
    }
    for name in ["Changes", "Submits", "Asks"] {
        assert!(check("list_tasks", &protocol(name), change).is_some());
    }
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
