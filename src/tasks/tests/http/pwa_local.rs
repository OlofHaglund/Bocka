//! The service worker of a Bocka without a server, `public/sw-local.js` (APP010,
//! `design/local-first.md` "Local only, as built"): it stores the app's own files and nothing
//! else (APP010-A1, A3). Checked by reading its source, as in [`super::pwa`]; what it does is
//! tested by `scripts/browser-test.py --local`.

use super::pwa::{in_order, part, public, worker};

/// The source without comment lines and white space.
fn code() -> String {
    worker("/sw-local.js")
}

/// All files that are stored whatever the page says exist, and none of them has data: they
/// are the app's empty page (`every_page_is_the_same_empty_document`) and static files.
#[test]
fn the_fixed_files_are_the_apps_own() {
    let code = code();
    assert!(code.contains("constHOME='/';") && code.contains("constOFFLINE_PAGE='/offline.html';"));
    let list = part(&code, "constFIXED=[");
    let (list, _) = list.split_once("];").unwrap();
    let files: Vec<&str> = list.split(',').filter(|file| !file.is_empty()).collect();
    let expected = [
        "HOME",
        "OFFLINE_PAGE",
        "'/offline.css'",
        "'/manifest.webmanifest'",
        "'/icons/icon.svg'",
        "'/icons/apple-touch-icon.png'",
        "'/pkg/bocka.css'",
    ];
    assert_eq!(files, expected);
    for file in &expected[2..6] {
        assert!(!public(file.trim_matches('\'')).is_empty(), "{file}");
    }
}

/// Something is stored in one place only, all at once, and only addresses under `/pkg/` of
/// the app itself are added to the fixed files: a page can't have anything else stored.
#[test]
fn only_files_of_the_app_are_stored() {
    let code = code();
    let message = part(&code, "self.addEventListener('message',");
    in_order(
        message,
        &[
            "if(!Array.isArray(event.data))return;",
            "constfiles=newSet(FIXED);",
            "ofevent.data.slice(0,50))",
            "if(url.origin===self.location.origin&&url.pathname.startsWith('/pkg/'))\
             files.add(url.pathname);",
            "caches.open(CACHE)",
            "cache.addAll([...files].map((path)=>newRequest(path,{cache:'no-cache'})))",
            // What this version doesn't use any more goes.
            "if(!files.has(newURL(stored.url).pathname))awaitcache.delete(stored);",
        ],
    );
    for once in [".addAll(", "files.add(", "newSet("] {
        assert_eq!(code.matches(once).count(), 1, "{once}");
    }
    for other in [
        ".put(",
        "cache.add(",
        ".clone(",
        "['put']",
        "['add']",
        "FIXED.push",
        "event.data.",
        "localStorage",
        "navigator.storage",
        "BroadcastChannel",
        "importScripts",
        "eval(",
    ] {
        let count = code.matches(other).count();
        let expected = usize::from(other == "event.data."); // `.slice` above
        assert_eq!(count, expected, "{other}");
    }
    // The word is only in the comment at the top.
    assert!(!code.contains("indexedDB"));
    // An answer is only passed on, never kept.
    let answer = part(&code, "asyncfunctionanswer(");
    assert!(!answer.contains("cache.add") && !answer.contains("cache.delete"));
}

/// Only stored files answer a request, and only of the app's own address: other methods and
/// other origins are left alone, and every page is the same stored document, except the guide.
#[test]
fn other_requests_are_left_alone() {
    let code = code();
    in_order(
        part(&code, "functionstoredName("),
        &[
            "if(request.method!=='GET')returnnull;",
            "if(url.origin!==self.location.origin)returnnull;",
            "if(request.mode!=='navigate')returnurl.pathname;",
            "url.pathname==='/doc'||url.pathname.startsWith('/doc/');",
            "returnisGuide?OFFLINE_PAGE:HOME;",
        ],
    );
    let fetch = part(&code, "self.addEventListener('fetch',");
    in_order(
        fetch,
        &[
            "=storedName(event.request);",
            "if(name)event.respondWith(answer(event.request,name));",
        ],
    );
    let answer = part(&code, "asyncfunctionanswer(");
    in_order(
        answer,
        &[
            "cache.match(name,{ignoreVary:true})",
            "if(!stored)returnfetch(request);",
            "fetch(request).catch(()=>stored)",
        ],
    );
    // No request of its own but for the files, and nothing to another address.
    assert_eq!(code.matches("fetch(").count(), 2);
    for other in ["://", "XMLHttpRequest", "sendBeacon", "WebSocket"] {
        assert!(!code.contains(other), "{other}");
    }
}

/// Activation deletes the stores of other versions, also that of `sw.js` after a change from a
/// server with data.
#[test]
fn other_stores_are_deleted() {
    let code = code();
    in_order(
        part(&code, "self.addEventListener('activate',"),
        &[
            "event.waitUntil(",
            "ofawaitcaches.keys()",
            "if(name!==CACHE)awaitcaches.delete(name)",
        ],
    );
    assert_eq!(code.matches("caches.open(").count(), 2);
    assert_eq!(code.matches("caches.open(CACHE)").count(), 2);
    assert!(!worker("/sw.js").contains(&"bocka-app-1".to_owned()));
}

/// There are no notifications without a server.
#[test]
fn there_is_no_push() {
    let code = code();
    for other in [
        "'push'",
        "showNotification",
        "notificationclick",
        "pushManager",
    ] {
        assert!(!code.contains(other), "{other}");
    }
}
