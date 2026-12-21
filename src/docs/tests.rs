//! Tests of the user guide pages (DOC001), written from
//! `user-stories/DOC001-Offline-Doc.md` and `design/documentation.md`: the list of
//! pages against the files in `docs/`, the links between them, the renderer with
//! hostile Markdown, and `/doc` through the real router. The security headers of
//! `/doc` are in `auth/tests/headers.rs`, its place in the redirect table in
//! `auth/tests/http.rs`, and the way there from the settings in
//! `scripts/browser-test.py`.

use std::{collections::HashSet, path::Path as FsPath};

use sqlx::PgPool;

use super::*;
use crate::auth::{
    session,
    tests::harness::{Call, Reply, app, redirects_to, send},
};

/// The line at the end of every page.
const VERSION_LINE: &str = concat!(
    "Documentation for Bocka version ",
    env!("CARGO_PKG_VERSION"),
    "</p>"
);

/// The folder of the guide.
fn docs_dir() -> std::path::PathBuf {
    FsPath::new(env!("CARGO_MANIFEST_DIR")).join("docs")
}

/// Every `.md` file under `dir`, as a path relative to `docs/` with `/`.
fn markdown_files(dir: &FsPath, prefix: &str, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        if path.is_dir() {
            markdown_files(&path, &format!("{prefix}{name}/"), out);
        } else if name.ends_with(".md") {
            out.push(format!("{prefix}{name}"));
        }
    }
}

/// The values of the attribute `name` in `html`.
fn attributes<'a>(html: &'a str, name: &str) -> Vec<&'a str> {
    html.split(&format!(" {name}=\""))
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap())
        .collect()
}

/// The ids of the headings in rendered HTML.
fn heading_ids(html: &str) -> Vec<&str> {
    ["<h1", "<h2", "<h3", "<h4", "<h5", "<h6"]
        .iter()
        .flat_map(|open| html.split(open).skip(1))
        .map(|rest| attributes(rest.split('>').next().unwrap(), "id")[0])
        .collect()
}

/// The rendered text of the page made from `file`.
fn rendered(file: &str) -> &'static str {
    let at = PAGES.iter().position(|page| page.file == file);
    &RENDERED[at.unwrap_or_else(|| panic!("{file} is not a page"))]
}

/// The destinations of the links in a Markdown text (`[text](destination)`).
fn written_links(markdown: &str) -> Vec<&str> {
    markdown
        .split("](")
        .skip(1)
        .map(|rest| rest.split(')').next().unwrap())
        .collect()
}

/// Sets a (dummy) password, so that the instance counts as set up, and logs in.
async fn login(pool: &PgPool) -> String {
    sqlx::query("UPDATE instance SET password_hash = 'not-a-real-hash' WHERE id = 1")
        .execute(pool)
        .await
        .unwrap();
    session::create(pool).await.unwrap().token
}

/// True when the reply has nothing of the guide and does not tell the version.
fn tells_nothing(reply: &Reply) -> bool {
    !["doc-menu", "doc-text", "Bocka version", "<h1", "<html"]
        .iter()
        .any(|part| reply.body.contains(part))
        && !reply.body.contains(env!("CARGO_PKG_VERSION"))
}

// ---- the files of the guide --------------------------------------------------

/// DOC001-A4: every `.md` file under `docs/` is a page, there are no other pages, and
/// each has the address that `design/documentation.md` gives it.
#[test]
fn every_file_is_a_page_and_every_page_a_file() {
    let mut files = Vec::new();
    markdown_files(&docs_dir(), "", &mut files);
    files.sort();
    assert!(files.len() >= 12, "{files:?}");
    let mut pages: Vec<&str> = PAGES.iter().map(|page| page.file).collect();
    pages.sort();
    assert_eq!(pages, files, "add the file to PAGES in src/docs.rs");

    for page in &PAGES {
        let stem = page.file.strip_suffix(".md").unwrap();
        let want = match stem {
            "bocka" => "/doc".to_owned(),
            stem => format!("/doc/{}", stem.strip_suffix("/index").unwrap_or(stem)),
        };
        assert_eq!(page.href(), want, "{}", page.file);
    }
    assert_eq!(PAGES[0].file, "bocka.md", "the first page is first");
}

/// Every page has the text of its own file and the title of its front matter; the
/// front matter itself is not shown.
#[test]
fn pages_have_the_title_and_text_of_their_file() {
    for page in &PAGES {
        let file = page.file;
        let text = std::fs::read_to_string(docs_dir().join(file)).unwrap();
        assert_eq!(page.source, text, "{file}");
        let title = text
            .lines()
            .skip(1)
            .take_while(|line| *line != "---")
            .find_map(|line| line.strip_prefix("title: "))
            .unwrap_or_else(|| panic!("{file} has no title"));
        assert_eq!(page.title(), title, "{file}");
        let html = rendered(file);
        assert!(html.contains("<h1 "), "{file} has no main heading");
        assert!(!html.contains("nav_order"), "{file}: {html:.200}");
    }
}

/// The value of `key` in the front matter of a file.
fn front_matter_field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .skip(1)
        .take_while(|line| *line != "---")
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
        .map(str::trim)
}

/// The place of a page among its neighbours on the public site (Just the Docs):
/// numbers before words, words by the alphabet, no `nav_order` last, then the title.
#[derive(Debug, PartialEq, PartialOrd)]
enum NavOrder {
    /// A number, such as `4.1`.
    Number(f64),
    /// A word.
    Word(String),
    /// No `nav_order`.
    Missing,
}

/// The files of the guide in the order of the public site's menu, from the front matter
/// of the files in `docs/`: the pages without a `parent`, each followed by its children.
fn files_in_menu_order() -> Vec<String> {
    let mut files = Vec::new();
    markdown_files(&docs_dir(), "", &mut files);
    // (parent, order, title, file)
    let mut pages: Vec<(Option<String>, NavOrder, String, String)> = files
        .into_iter()
        .map(|file| {
            let text = std::fs::read_to_string(docs_dir().join(&file)).unwrap();
            let field = |key| front_matter_field(&text, key);
            let order = match field("nav_order") {
                Some(value) => value
                    .parse()
                    .map_or_else(|_| NavOrder::Word(value.to_owned()), NavOrder::Number),
                None => NavOrder::Missing,
            };
            let title = field("title").expect("a title").to_owned();
            (field("parent").map(str::to_owned), order, title, file)
        })
        .collect();
    pages.sort_by(|a, b| (&a.1, &a.2).partial_cmp(&(&b.1, &b.2)).unwrap());
    let mut ordered = Vec::new();
    for (_, _, title, file) in pages.iter().filter(|page| page.0.is_none()) {
        ordered.push(file.clone());
        let children = pages.iter().filter(|page| page.0.as_ref() == Some(title));
        ordered.extend(children.map(|page| page.3.clone()));
    }
    // A page with an unknown parent, or below a child, would be missing.
    assert_eq!(ordered.len(), pages.len(), "{ordered:?} of {pages:?}");
    ordered
}

/// The menu has the order of the public site's menu, taken from the front matter
/// (owner, `design/documentation.md` "Pages").
#[test]
fn the_menu_has_the_order_of_the_public_site() {
    assert!(NavOrder::Number(10.0) > NavOrder::Number(9.5));
    assert!(NavOrder::Word("a".into()) > NavOrder::Number(10.0));
    assert!(NavOrder::Word("b".into()) > NavOrder::Word("a".into()));
    let pages: Vec<&str> = PAGES.iter().map(|page| page.file).collect();
    assert_eq!(pages, files_in_menu_order());
    // The same in words, so that a mistake in the rule above shows.
    let names = [
        "bocka",
        "installation/index",
        "installation/debian",
        "installation/docker",
        "installation/podman",
        "installation/build",
        "installation/app",
        "tasks",
        "views",
        "events",
        "templates",
        "settings",
    ];
    assert_eq!(pages, names.map(|name| format!("{name}.md")));
    // The rendered menu.
    let html = document("x", "", None, Theme::System);
    let nav = html.split("<nav").nth(1).unwrap();
    let nav = nav.split("</nav>").next().unwrap();
    let want = names.map(|name| match name {
        "bocka" => "/doc".to_owned(),
        name => format!("/doc/{}", name.strip_suffix("/index").unwrap_or(name)),
    });
    assert_eq!(attributes(nav, "href"), want);
}

/// DOC001-A4: every relative link that is written in the guide leads to a page, is
/// rendered as a link to it, and its heading exists there.
#[test]
fn every_link_inside_the_guide_has_a_target() {
    let mut checked = 0;
    for page in &PAGES {
        for dest in written_links(page.source) {
            if ["http://", "https://", "mailto:"]
                .iter()
                .any(|scheme| dest.starts_with(scheme))
            {
                continue;
            }
            let label = format!("{} -> {dest}", page.file);
            let (path, heading) = match dest.split_once('#') {
                Some((path, heading)) => (path, Some(heading)),
                None => (dest, None),
            };
            // The page it means, found through the file system.
            let target = if path.is_empty() {
                page.file.to_owned()
            } else {
                let from = docs_dir().join(page.file);
                let file = from.parent().unwrap().join(path).canonicalize();
                let file = file.unwrap_or_else(|_| panic!("{label}: no such file"));
                let docs = docs_dir().canonicalize().unwrap();
                file.strip_prefix(docs).unwrap().to_str().unwrap().into()
            };
            let html = rendered(&target);
            if let Some(heading) = heading {
                assert!(heading_ids(html).contains(&heading), "{label}: no heading");
            }
            let mut href = if path.is_empty() {
                String::new()
            } else {
                let to = PAGES.iter().find(|page| page.file == target).unwrap();
                to.href()
            };
            if let Some(heading) = heading {
                href += &format!("#{heading}");
            }
            let hrefs = attributes(rendered(page.file), "href");
            assert!(hrefs.contains(&href.as_str()), "{label}: not {href}");
            checked += 1;
        }
    }
    assert!(checked >= 3, "only {checked} links were found");
}

/// DOC001-A4: every link that a page does have goes to a page of the guide with that
/// heading, or to the web.
#[test]
fn every_rendered_link_is_a_page_or_a_web_address() {
    for page in &PAGES {
        for href in attributes(rendered(page.file), "href") {
            let label = format!("{}: {href}", page.file);
            if href.starts_with("https://") || href.starts_with("http://") {
                continue;
            }
            let (path, heading) = href.split_once('#').unwrap_or((href, ""));
            let to = if path.is_empty() {
                page
            } else {
                let found = PAGES.iter().find(|page| page.href() == path);
                found.unwrap_or_else(|| panic!("{label}: no such page"))
            };
            if !heading.is_empty() {
                let ids = heading_ids(rendered(to.file));
                assert!(ids.contains(&heading), "{label}: no such heading");
            }
        }
    }
}

/// No page has the same id twice, also not one that the frame around the text uses,
/// and no heading is without one.
#[test]
fn heading_ids_are_unique_on_every_page() {
    for page in &PAGES {
        let html = document(
            page.title(),
            rendered(page.file),
            Some(page.name),
            Theme::System,
        );
        let ids = attributes(&html, "id");
        let unique: HashSet<&&str> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "{}: {ids:?}", page.file);
        assert!(!ids.contains(&""), "{}: {ids:?}", page.file);
    }
}

// ---- the renderer --------------------------------------------------------------

/// Headings get the id that Jekyll gives them: lowercase, letters, digits, `-` and
/// `_`, with `-` for a space.
#[test]
fn headings_get_the_ids_of_the_public_site() {
    for (markdown, id) in [
        ("# Backup and restore", "backup-and-restore"),
        ("## What's *new*, in `v1_2`?", "whats-new-in-v1_2"),
        ("### Åka - iväg!", "åka---iväg"),
        ("## [Docker](docker.md) & Podman", "docker--podman"),
        ("## \"><script>", "script"),
    ] {
        let html = render("tasks.md", markdown);
        assert_eq!(attributes(&html, "id"), [id], "{markdown}: {html}");
    }
}

/// Links to files of the guide become links to their pages, from the file they stand
/// in; web and mail addresses are kept.
#[test]
fn links_lead_to_pages_and_the_web() {
    for (file, dest, href) in [
        ("tasks.md", "views.md", "/doc/views"),
        ("tasks.md", "./views.md", "/doc/views"),
        ("tasks.md", "bocka.md#features", "/doc#features"),
        ("tasks.md", "#timer", "#timer"),
        ("tasks.md", "installation/index.md", "/doc/installation"),
        (
            "installation/index.md",
            "docker.md",
            "/doc/installation/docker",
        ),
        ("installation/index.md", "../tasks.md", "/doc/tasks"),
        (
            "tasks.md",
            "https://example.org/a?b=1",
            "https://example.org/a?b=1",
        ),
        ("tasks.md", "http://example.org", "http://example.org"),
        (
            "tasks.md",
            "mailto:someone@example.org",
            "mailto:someone@example.org",
        ),
    ] {
        let html = render(file, &format!("See [the page]({dest})."));
        let want = format!("<p>See <a href=\"{href}\">the page</a>.</p>\n");
        assert_eq!(html, want, "{file} -> {dest}");
    }
    assert_eq!(
        render("tasks.md", "<someone@example.org>"),
        "<p><a href=\"mailto:someone@example.org\">someone@example.org</a></p>\n"
    );
}

/// DOC001-A2: a link with another scheme, to something that is not a page or out of
/// the guide becomes its text.
#[test]
fn other_links_become_plain_text() {
    for dest in [
        "javascript:alert(1)",
        "JaVaScRiPt:alert(1)",
        "<\u{1}javascript:alert(1)>",
        "<java\tscript:alert(1)>",
        "javascript&colon;alert(1)",
        "&#106;avascript:alert(1)",
        "vbscript:x",
        "data:text/html;base64,PHNjcmlwdD4=",
        "file:///etc/passwd",
        "//evil.example",
        "/settings",
        "/doc/tasks",
        "../secret.md",
        "../../etc/passwd",
        "tasks",
        "nope.md",
        "_config.yml",
        "?x",
        "",
    ] {
        let html = render("tasks.md", &format!("See [**the** page]({dest})."));
        assert_eq!(
            html, "<p>See <strong>the</strong> page.</p>\n",
            "{dest:?} is not plain text"
        );
    }
    // The other ways to write a link.
    for markdown in [
        "[x][1]\n\n[1]: javascript:alert(1)",
        "[1]\n\n[1]: data:text/html,x",
        "<javascript:alert(1)>",
        "[![x](javascript:alert(1))](javascript:alert(2))",
    ] {
        let html = render("tasks.md", markdown);
        assert!(!html.contains("<a"), "{markdown}: {html}");
        assert!(!html.contains("<img"), "{markdown}: {html}");
        assert!(!html.contains("href"), "{markdown}: {html}");
    }
}

/// DOC001-A2: raw HTML, in a block, in a line and in every place that can hold text,
/// is shown as text; nothing in the Markdown gets out of an attribute.
#[test]
fn raw_html_is_text() {
    let hostile = "<script>alert(1)</script>";
    let shown = "&lt;script&gt;alert(1)&lt;/script&gt;";
    for markdown in [
        hostile.to_owned(),
        format!("a {hostile} b"),
        format!("# {hostile}"),
        format!("- {hostile}"),
        format!("> {hostile}"),
        format!("**{hostile}**"),
        format!("`{hostile}`"),
        format!("```\n{hostile}\n```"),
        format!("    {hostile}"),
        format!("| a |\n|---|\n| {hostile} |"),
        format!("[{hostile}](https://example.org)"),
        format!("[{hostile}](javascript:x)"),
        format!("![{hostile}](x.png)"),
        format!("<div onclick=\"x\">\n{hostile}\n</div>"),
    ] {
        let html = render("tasks.md", &markdown);
        assert!(html.contains(shown), "{markdown}: {html}");
        assert!(!html.contains("<script"), "{markdown}: {html}");
        assert!(!html.contains("<div"), "{markdown}: {html}");
    }
    for markdown in [
        "<img src=x onerror=alert(1)>",
        "a <img src=x onerror=alert(1)> b",
        "<iframe src=\"https://example.org\"></iframe>",
        "<!-- <img src=x onerror=alert(1)> -->",
        "<a href=\"javascript:alert(1)\">x</a>",
        "<style>body { display: none }</style>",
    ] {
        let html = render("tasks.md", markdown);
        for tag in ["<img", "<iframe", "<!--", "<a", "<style"] {
            assert!(!html.contains(tag), "{markdown}: {html}");
        }
    }
    // A quote in a title, an address, a heading of a link or the language of a code block.
    for markdown in [
        "[x](https://example.org 'a\" onclick=\"alert(1)')",
        "[x](https://example.org/\"onclick=\"alert(1))",
        "[x](#a\"onclick=\"alert(1))",
        "[x](views.md#a\"onclick=\"alert(1))",
        "```x\"onclick=\"alert(1)\ny\n```",
    ] {
        let html = render("tasks.md", markdown);
        for tag in html.split('<').skip(1) {
            let tag = tag.split('>').next().unwrap();
            // Outside the quotes of its attributes a tag has no `onclick`.
            let outside: String = tag.split('"').step_by(2).collect();
            assert!(!outside.contains("onclick"), "{markdown}: {html}");
        }
    }
}

/// The front matter is taken off once; a file without one is shown as it is.
#[test]
fn front_matter_is_split_off() {
    assert_eq!(
        front_matter("---\ntitle:  A & B \nnav_order: 3\n---\n\n# A\n---\nb"),
        (Some("A & B"), "\n# A\n---\nb")
    );
    assert_eq!(front_matter("---\nnav_order: 3\n---\nb"), (None, "b"));
    for text in ["# A\n\ntitle: no", "---\ntitle: open", ""] {
        assert_eq!(front_matter(text), (None, text), "{text:?}");
    }
}

/// DOC001-A2: a title with markup is text in the title of the document.
#[test]
fn the_title_of_the_document_is_escaped() {
    let html = document("</title><script>x</script>", "", None, Theme::System);
    assert!(!html.contains("<script"), "{html}");
    assert!(
        html.contains("<title>&lt;/title>&lt;script>x&lt;/script>"),
        "{html}"
    );
}

// ---- the answers over HTTP -----------------------------------------------------

/// `/doc` shows the first page and `/doc/<page>` every other page, each with its
/// text, the version, the list of all pages in order with only the current one
/// marked, and a link back to `/`. A slash at the end is ignored. A4: every answer is
/// `private, no-store`.
#[sqlx::test]
async fn every_page_is_shown_with_menu_version_and_way_back(pool: PgPool) {
    let token = login(&pool).await;
    let router = app(&pool);
    let menu: Vec<String> = PAGES.iter().map(Page::href).collect();
    for page in &PAGES {
        let href = page.href();
        let reply = send(&router, Call::get(&href).session(&token)).await;
        assert_eq!(reply.status, StatusCode::OK, "{href}");
        assert_eq!(
            reply.headers[header::CONTENT_TYPE],
            "text/html; charset=utf-8"
        );
        assert_eq!(reply.headers[header::CACHE_CONTROL], "private, no-store");
        let body = &reply.body;
        assert!(body.contains(rendered(page.file)), "{href}: another text");
        let title = format!(
            "<title>{} – Bocka documentation</title>",
            escape(page.title())
        );
        assert!(body.contains(&title), "{href}: {body:.400}");
        assert_eq!(body.matches(VERSION_LINE).count(), 1, "{href}");
        assert!(
            body.contains("<a href=\"/\">Back to Bocka</a>"),
            "{href}: no way back"
        );
        // The menu.
        let nav = body.split("<nav").nth(1).unwrap();
        let nav = nav.split("</nav>").next().unwrap();
        assert_eq!(attributes(nav, "href"), menu, "{href}");
        for other in &PAGES {
            let entry = format!(">{}</a>", escape(other.title()));
            assert!(nav.contains(&entry), "{href}: {entry}");
        }
        assert_eq!(body.matches("aria-current").count(), 1, "{href}");
        let marked = format!("<a href=\"{href}\" aria-current=\"page\">");
        assert!(nav.contains(&marked), "{href}: {nav}");

        let slash = send(&router, Call::get(&format!("{href}/")).session(&token)).await;
        assert_eq!(slash.status, StatusCode::OK, "{href}/");
        assert!(slash.body == reply.body, "{href}/ is another page");
    }
}

/// DOC001-A3: logged out, every page and every other name under `/doc` leads to
/// `/login`, also with a bad cookie, and before setup to `/setup`; the answer has no
/// documentation and no version, and is not stored.
#[sqlx::test]
async fn without_a_login_there_is_no_documentation(pool: PgPool) {
    let router = app(&pool);
    let mut paths: Vec<String> = PAGES.iter().map(Page::href).collect();
    paths.extend(["/doc/", "/doc/tasks/", "/doc/nope", "/doc/tasks.md"].map(String::from));
    let mut asked = 0;
    for target in ["/setup", "/login"] {
        if target == "/login" {
            login(&pool).await;
        }
        for path in &paths {
            for cookie in ["", "session=garbage", "theme=dark"] {
                let reply = send(&router, Call::get(path).cookie(cookie)).await;
                let label = format!("{path} {cookie:?} -> {target}");
                assert!(redirects_to(&reply, target), "{label}: {}", reply.status);
                assert!(tells_nothing(&reply), "{label}: {}", reply.body);
                assert_eq!(reply.headers[header::CACHE_CONTROL], "private, no-store");
                asked += 1;
            }
        }
    }
    assert_eq!(asked, 2 * 3 * paths.len());
}

/// DOC001-A3: the answer to a `HEAD` request without a login must not tell the length
/// of a page, which is another one in every version of the public guide, nor which
/// pages there are.
#[sqlx::test]
async fn head_requests_without_a_login_tell_nothing(pool: PgPool) {
    login(&pool).await;
    let router = app(&pool);
    let mut answers = HashSet::new();
    for path in [
        "/doc",
        "/doc/tasks",
        "/doc/installation/docker",
        "/doc/nope",
    ] {
        let mut call = Call::get(path);
        call.method = "HEAD";
        let reply = send(&router, call).await;
        assert!(tells_nothing(&reply), "{path}: {}", reply.body);
        let length = reply.headers.get(header::CONTENT_LENGTH).cloned();
        answers.insert(format!("{} {length:?}", reply.status));
    }
    assert_eq!(answers.len(), 1, "the pages can be told apart: {answers:?}");
}

/// DOC001-A1, A2: unknown names, file names, dot segments (plain and encoded),
/// absolute paths, markup and NUL are 404. The answer for a name is the same page for
/// every name, so it never repeats one and never has the text of a file.
#[sqlx::test]
async fn hostile_names_are_404_and_not_repeated(pool: PgPool) {
    let token = login(&pool).await;
    let router = app(&pool);
    let get = async |path: &str| send(&router, Call::get(path).session(&token)).await;
    let plain = get("/doc/nope").await;
    assert_eq!(plain.status, StatusCode::NOT_FOUND);
    assert!(plain.body.contains("<h1>Page not found</h1>"));
    assert!(!plain.body.contains("nope"), "{}", plain.body);
    assert!(!plain.body.contains("aria-current"), "no page is marked");
    let nav = plain.body.split("<nav").nth(1).unwrap();
    let nav = nav.split("</nav>").next().unwrap();
    assert_eq!(attributes(nav, "href").len(), PAGES.len());
    assert_eq!(plain.headers[header::CACHE_CONTROL], "private, no-store");

    let long = format!("/doc/{}", "a".repeat(5000));
    for path in [
        "/doc/tasks.md",
        "/doc/Tasks",
        "/doc/bocka",
        "/doc/installation/index",
        "/doc/installation/index.md",
        "/doc/installation/docker/x",
        "/doc/_config.yml",
        "/doc/CNAME",
        "/doc//etc/passwd",
        "/doc/%2Fetc%2Fpasswd",
        "/doc/..%2f..%2fetc%2fpasswd",
        "/doc/%2e%2e%2f%2e%2e%2fetc%2fpasswd",
        "/doc/..%5c..%5cetc%5cpasswd",
        "/doc/%252e%252e/settings",
        "/doc/file:%2F%2F%2Fetc%2Fpasswd",
        "/doc/%3Cscript%3Ealert(1)%3C%2Fscript%3E",
        "/doc/%22%3E%3Cimg%20src=x%20onerror=alert(1)%3E",
        "/doc/%00",
        "/doc/tasks%00",
        "/doc/tasks%00.md",
        "/doc/tasks%20",
        "/doc/nope?x=%3Cscript%3E",
        long.as_str(),
    ] {
        let reply = get(path).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path:.80}");
        assert!(
            reply.body == plain.body,
            "{path:.80}: {}",
            reply.body.lines().last().unwrap_or_default()
        );
    }
    // Refused before any page is looked for.
    for path in [
        "/doc/../settings",
        "/doc/../../etc/passwd",
        "/doc/./tasks",
        "/doc/%2e%2e/settings",
        "/doc/%2E%2e/%2e%2E/etc/passwd",
        "/doc/.%2e/settings",
        "/doc/tasks/..",
    ] {
        let reply = get(path).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(reply.body, "", "{path}");
    }
    // Bytes that are no text are an error too, without the name.
    let reply = get("/doc/tasks%ff%3Cscript%3E").await;
    assert!(reply.status.is_client_error(), "{}", reply.status);
    assert!(
        !reply.body.contains("script") && !reply.body.contains("tasks"),
        "{}",
        reply.body
    );
}

/// The pages and the "not found" page use the theme of the cookie; anything else in
/// it is the system theme and is not repeated (APP007-A1).
#[sqlx::test]
async fn pages_use_the_theme_of_the_cookie(pool: PgPool) {
    let token = login(&pool).await;
    let router = app(&pool);
    for path in ["/doc", "/doc/tasks", "/doc/nope"] {
        for (cookie, theme) in [
            ("other=1", "system"),
            ("theme=system", "system"),
            ("theme=light", "light"),
            ("theme=dark", "dark"),
            ("theme=evilname", "system"),
            ("theme=dark\"><script>alert(1)</script>", "system"),
        ] {
            let call = Call::get(path).session(&token).cookie(cookie);
            let reply = send(&router, call).await;
            let want = format!("<html lang=\"en\" data-theme=\"{theme}\">");
            assert!(reply.body.contains(&want), "{path} {cookie}");
            assert!(!reply.body.contains("evilname"), "{path} {cookie}");
            assert!(!reply.body.contains("<script"), "{path} {cookie}");
        }
    }
}

/// About in the settings links to `/doc` once, as an address outside the client-side
/// router (`rel="external"`). The link in the left pane is tested in
/// `tasks/tests/http/templates.rs`.
#[sqlx::test]
async fn the_settings_link_to_the_documentation(pool: PgPool) {
    let token = login(&pool).await;
    let reply = send(&app(&pool), Call::get("/settings").session(&token)).await;
    assert_eq!(reply.status, StatusCode::OK);
    let about = reply
        .body
        .split("<section aria-labelledby=\"about-heading\"")
        .nth(1)
        .expect("the About section");
    let about = about.split("</section>").next().unwrap();
    let link = about.split("<a").nth(1).expect("a link");
    assert_eq!(attributes(link, "href"), ["/doc"], "{link}");
    assert_eq!(attributes(link, "rel"), ["external"], "{link}");
    assert!(
        link.contains(">Documentation for this version</a>"),
        "{link}"
    );
    assert_eq!(about.matches("href=\"/doc\"").count(), 1);
}
