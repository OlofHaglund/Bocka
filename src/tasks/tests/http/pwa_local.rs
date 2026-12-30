//! The service worker `public/sw-local.js` (APP010, `design/local-first.md` "Local only, as
//! built"), which `sw.js` includes when there is a server (`design/sync.md`): it stores the app's own files and nothing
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
        "'/fonts/familjen-grotesk-latin.woff2'",
        "'/fonts/familjen-grotesk-latin-ext.woff2'",
        "'/pkg/bocka.css'",
    ];
    assert_eq!(files, expected);
    for file in &expected[2..8] {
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
            "constfresh=awaitPromise.all([...files].map(async(path)=>{\
             constanswer=awaitfetch(newRequest(path,{cache:'no-cache'}));",
            // Without a session the server leads to the login page, which is not stored.
            "if(!answer.ok||answer.redirected)thrownewError(path);",
            // All have arrived and are good before the first one is stored.
            "return[path,answer];}));",
            "for(const[path,answer]offresh)awaitcache.put(path,answer);",
            // What this version doesn't use any more goes.
            "if(!files.has(newURL(stored.url).pathname))awaitcache.delete(stored);",
        ],
    );
    for once in [".put(", "files.add(", "newSet("] {
        assert_eq!(code.matches(once).count(), 1, "{once}");
    }
    for other in [
        "cache.add",
        "caches.put",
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
    assert!(!answer.contains("cache.put") && !answer.contains("cache.delete"));
}

/// Only stored files answer a request, and only of the app's own address: other methods and
/// other origins and the download of a backup are left alone, and every page is the same stored
/// document, except the guide.
#[test]
fn other_requests_are_left_alone() {
    let code = code();
    in_order(
        part(&code, "functionstoredName("),
        &[
            "if(request.method!=='GET')returnnull;",
            "if(url.origin!==self.location.origin)returnnull;",
            "if(request.mode!=='navigate')returnurl.pathname;",
            "if(url.pathname==='/settings/backup.json')returnnull;",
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
    assert_eq!(code.matches("fetch(").count(), 3);
    assert_eq!(code.matches("fetch(request)").count(), 2);
    assert_eq!(code.matches("respondWith(").count(), 1);
    for other in ["://", "XMLHttpRequest", "sendBeacon", "WebSocket"] {
        assert!(!code.contains(other), "{other}");
    }
}

/// Activation deletes the stores of other versions, also the one with the offline page that
/// `sw.js` had before the sync.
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
    assert!(code.contains("constCACHE='bocka-app-1';"));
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
