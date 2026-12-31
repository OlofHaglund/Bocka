#!/usr/bin/env python3
"""Browser regression test: the behaviour that exists only in the browser.

Usage:
  scripts/browser-test.py [--local] [--build] [--only SCENARIO[,SCENARIO...]] [--list]

  --build   run `scripts/docs.sh` (the user guide, with podman) and `cargo leptos
            build` first (otherwise the newest existing build is tested:
            target/debug/bocka or target/release/bocka, target/site with the guide
            in target/site/doc)
  --local   test the app without a server's data (LOCAL_ONLY, APP010): the tasks are in
            the browser. Other scenarios, and those of the ordinary run that fit
  --only X  run only these scenarios (the first-run setup always runs)
  --list    list the scenarios (of the run with --local, if that is given) and exit

Run it before a release and after changes to the pages (design/release.md).

It starts the built app on a free port with a new data file and drives a headless
Firefox with an empty profile over Marionette, the remote protocol built into
Firefox. A small tool, examples/edit-test-data.rs, which cargo builds at the start of
every run, changes the data file so that no scenario has to wait for minutes. Clicks, keys and pointer moves are sent as input to the browser, not as
JavaScript events; JavaScript is used to look at the page, and the one exception
(dragging with the mouse, see `drag_with_mouse` and `drag_to_part`) is explained there. `description`
also makes the page's requests fail for a moment, and keeps a link from opening.
`offline`, `leaving` and `other_data` stop the server of this run and start it again.
With a server the browser works on a copy (APP010), so every page that is loaded waits for a
sync (`Browser.synced`), and `Run.call` sends what waits before another device does something.
`devices` and those after it use a second Firefox as a second device.

With --local the records are changed in the browser's IndexedDB instead of the data file,
`failed_save` makes the browser refuse a record, `tabs` clicks in two tabs at once with
JavaScript, `no_connection` stops the server, `backup` starts a second, ordinary one, and
`days` changes the time zone of the pages, for which this Firefox lets Marionette into its
own settings (MOZ_REMOTE_ALLOW_SYSTEM_ACCESS).

A WARNING about "could not compile" is a rare fault of Firefox or of the computer,
not of the app: see `Browser.compile_fault`.

Every step prints PASS, FAIL or KNOWN BUG. After a FAIL the rest of that scenario
is left out, the other scenarios still run, and a screenshot is saved in
target/browser-test/. Uncaught errors and console errors of the page also fail,
and so do panics in the server log. The exit status is 1 if anything FAILed, 2 if
the test could not run, 130 after Ctrl-C.

Isolation: the binary and the site files are copied to a temporary directory in
target/ first (a rebuild can't change them during the run), which also holds the data
file, the Firefox profile and its home directory. The owner password is random. The app,
Firefox and the directory are always removed at the end, and nothing else.

Needs: Python 3 (standard library only), cargo, firefox; podman only for --build.
"""

import argparse
import base64
import contextlib
import datetime
import http.client
import json
import os
import pathlib
import re
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

ROOT = pathlib.Path(__file__).resolve().parent.parent
SHOTS = ROOT / "target" / "browser-test"
# What the build is made from; used for the "sources are newer" warning.
SOURCES = ["src", "style", "public", "Cargo.toml", "Cargo.lock"]
# Longest wait for a condition, in seconds, and the pause between two looks.
TIMEOUT = 10.0
POLL = 0.03

# WebDriver key codes.
ENTER, TAB, ESCAPE = "\ue007", "\ue004", "\ue00c"
SHIFT, CONTROL, F10 = "\ue008", "\ue009", "\ue03a"
UP, DOWN, END, BACKSPACE = "\ue013", "\ue015", "\ue010", "\ue003"
# The key that marks an element reference in WebDriver JSON.
ELEMENT = "element-6066-11e4-a52e-4f735466cecf"


class CannotRun(Exception):
    """The test can't run at all (no build, no browser)."""


class CheckFailed(Exception):
    """An expectation about the app did not hold."""


class StopScenario(Exception):
    """A step failed; the rest of its scenario depends on it."""


class MarionetteError(Exception):
    """An error answer from Firefox; `kind` is the WebDriver error name."""

    def __init__(self, kind, message):
        super().__init__(f"{kind}: {message}")
        self.kind = kind


# ---- the app, its data and Firefox --------------------------------------------


def run_quiet(command, **kwargs):
    """Runs a command in its own session (Ctrl-C must not cut off a clean-up)."""
    return subprocess.run(
        command, capture_output=True, text=True, start_new_session=True, **kwargs
    )


def stop_group(process, grace=5):
    """Stops a process started with its own session, and all its children."""
    for sig, wait in ((signal.SIGTERM, grace), (signal.SIGKILL, 5)):
        with contextlib.suppress(ProcessLookupError):
            os.killpg(process.pid, sig)
        with contextlib.suppress(subprocess.TimeoutExpired):
            process.wait(wait)
        # The children may outlive the main process for a moment.
        deadline = time.monotonic() + wait
        while time.monotonic() < deadline:
            try:
                os.killpg(process.pid, 0)
            except ProcessLookupError:
                return
            time.sleep(POLL)


def newest_build():
    """The binary to test: the newer of the debug and the release build.

    `target/site` holds the browser part of the latest build only, so the other
    binary would not fit it.
    """
    binaries = [ROOT / "target" / kind / "bocka" for kind in ("debug", "release")]
    binaries = [path for path in binaries if path.is_file()]
    site = ROOT / "target" / "site"
    if not binaries or not (site / "pkg" / "bocka.wasm").is_file():
        raise CannotRun("no build found: run `cargo leptos build`, or use --build")
    binary = max(binaries, key=lambda path: path.stat().st_mtime)
    built = min(binary.stat().st_mtime, (site / "pkg" / "bocka.wasm").stat().st_mtime)
    newer = [
        path
        for source in SOURCES
        for path in ([ROOT / source] if (ROOT / source).is_file() else (ROOT / source).rglob("*"))
        # Unit tests (`src/**/tests*`) are not part of the build.
        if path.is_file() and "tests" not in path.parts and path.name != "tests.rs"
        if path.stat().st_mtime > built
    ]
    if newer:
        print(
            f"WARNING: {len(newer)} source file(s) are newer than the build, e.g. "
            f"{newer[0].relative_to(ROOT)}: this tests the OLD build (use --build)"
        )
    # The user guide (DOC001) is built by scripts/docs.sh from docs/ and doc-build/.
    guide = site / "doc" / "index.html"
    if not guide.is_file():
        print("WARNING: target/site/doc has no guide: the guide scenario fails "
              "(run scripts/docs.sh before cargo leptos build, or use --build)")
    else:
        newer = [
            path
            for source in ("docs", "doc-build", "Cargo.toml")
            for path in ([ROOT / source] if (ROOT / source).is_file() else (ROOT / source).rglob("*"))
            if path.is_file() and path.stat().st_mtime > guide.stat().st_mtime
        ]
        if newer:
            print(f"WARNING: {newer[0].relative_to(ROOT)} is newer than the built guide in "
                  "target/site/doc: run scripts/docs.sh and cargo leptos build (or use --build)")
    return binary, site


def build_data_tool():
    """Builds the tool that changes the data file; it is no part of the app."""
    command = ["cargo", "build", "--quiet", "--features", "ssr", "--example", "edit-test-data"]
    if subprocess.run(command, cwd=ROOT).returncode != 0:
        raise CannotRun("the tool examples/edit-test-data.rs could not be built")
    return ROOT / "target" / "debug" / "examples" / "edit-test-data"


class Data:
    """The data file of this run, changed while the app runs."""

    def __init__(self, work, tool):
        self.file = work / "bocka.redb"
        self.tool = shutil.copy2(tool, work / "edit-test-data")

    def _edit(self, *command):
        result = run_quiet([str(self.tool), str(self.file), *command])
        if result.returncode != 0:
            raise CheckFailed(f"could not change the data ({command[0]}): {result.stderr.strip()[:300]}")

    def age_records(self):
        """Makes everything an hour older.

        The app limits how much can be created per minute (5 views and events, 20
        tasks, 20 tags), and a run needs more; waiting would take minutes. The order
        of the records stays the same.
        """
        self._edit("age")

    def end_timers(self, after):
        """Lets the running timers (TK013) end in `after` seconds, so that no scenario
        has to wait for a whole minute."""
        self._edit("end-timers", str(after))

    def refuse_timers(self):
        """Marks the ended timers as if their actions had met the limit of tasks."""
        self._edit("refuse-timers")


class LocalData:
    """The records in the browser (--local), changed from a page of the app's address."""

    def __init__(self, work):
        self.downloads = work / "downloads"
        self.browser = None

    def change(self, edit):
        """Calls the JavaScript function `edit(record, key)` with every record that is JSON
        and saves what it changed, in one transaction."""
        # Opening a database that isn't there would make an empty one, without a store.
        self.browser.js("""indexedDB.databases().then((all) => !all.some((db) => db.name === 'bocka') || new Promise((done, fail) => {
            const edit = %s;
            const request = indexedDB.open('bocka');
            request.onerror = () => fail(request.error);
            request.onsuccess = () => {
                const work = request.result.transaction('records', 'readwrite');
                work.objectStore('records').openCursor().onsuccess = (event) => {
                    const cursor = event.target.result;
                    if (!cursor) return;
                    if (cursor.key[0] !== 'format') {
                        const record = JSON.parse(cursor.value);
                        edit(record, cursor.key);
                        const text = JSON.stringify(record);
                        if (text !== cursor.value) cursor.update(text);
                    }
                    cursor.continue();
                };
                work.oncomplete = () => { request.result.close(); done(true); };
                work.onabort = () => fail(work.error);
            };
        }))""" % edit)

    def put(self, key, text):
        """Stores one record."""
        self.browser.js("""new Promise((done, fail) => {
            const request = indexedDB.open('bocka');
            request.onerror = () => fail(request.error);
            request.onsuccess = () => {
                const work = request.result.transaction('records', 'readwrite');
                work.objectStore('records').put(b, a);
                work.oncomplete = () => { request.result.close(); done(true); };
                work.onabort = () => fail(work.error);
            };
        })""", key, text)

    def age_records(self):
        """See [`Data.age_records`]."""
        if self.browser.js("location.origin") == self.browser.base:
            self.change("(record) => { if (record.created_at) record.created_at -= 3600e6; }")

    def end_timers(self, after):
        """See [`Data.end_timers`]."""
        self.change("(record) => { if (record.timer?.ends_at) record.timer.ends_at = (Date.now() + %d) * 1000; }" % (after * 1000))

    def forget_downloads(self):
        """Deletes the files that the browser of this run has saved."""
        shutil.rmtree(self.downloads, ignore_errors=True)
        self.downloads.mkdir()

    def wait_download(self):
        """Waits until exactly one file is saved; returns its text."""
        deadline = time.monotonic() + TIMEOUT
        while time.monotonic() < deadline:
            files = list(self.downloads.iterdir())
            if len(files) == 1 and re.fullmatch(r"bocka-backup-\d{4}-\d\d-\d\d[.]json", files[0].name):
                with contextlib.suppress(ValueError):  # not all of it is there yet
                    text = files[0].read_text()
                    json.loads(text)
                    return text
            time.sleep(POLL)
        raise CheckFailed(f"no backup was saved, there is {[file.name for file in files]}")


class App:
    """The server under test, running from copies of the binary and the site."""

    def __init__(self, work, binary, site, data=None):
        shutil.copy2(binary, work / "bocka")
        # The app also looks for a .env in the directories above, where the project's is.
        (work / ".env").touch()
        self.site = shutil.copytree(site, work / "site")
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            self.port = probe.getsockname()[1]
        self.base = f"http://localhost:{self.port}"
        self.work = work
        self.log_path = work / "server.log"
        # Without a data file: Bocka without a server (--local).
        kind = {"DATA_FILE": str(data.file)} if data else {"LOCAL_ONLY": "true"}
        self.environment = kind | {
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "LEPTOS_SITE_ADDR": f"127.0.0.1:{self.port}",
            "LEPTOS_SITE_ROOT": str(work / "site"),
            "LEPTOS_OUTPUT_NAME": "bocka",
            "RUST_BACKTRACE": "1",
        }
        self.process = None
        self.start()

    def start(self):
        """Starts the server, always on the same port and with the same data."""
        with open(self.log_path, "ab") as log:
            self.process = subprocess.Popen(
                [self.work / "bocka"], cwd=self.work, env=self.environment, start_new_session=True,
                stdin=subprocess.DEVNULL, stdout=log, stderr=log,
            )

    def stop(self):
        """Stops the server, if it runs."""
        if self.process:
            stop_group(self.process)
            self.process = None

    @contextlib.contextmanager
    def stopped(self):
        """The server is stopped inside the block and runs again after it, also when
        a step in the block failed, unless the block has started it itself."""
        self.stop()
        try:
            yield
        finally:
            if not self.process:
                self.start()
            self.wait_ready()

    def wait_ready(self):
        """Waits until the server answers /healthz."""
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            if self.process.poll() is not None:
                break
            with contextlib.suppress(OSError, http.client.HTTPException):
                if self.request("GET", "/healthz")[0] == 200:
                    return
            time.sleep(POLL)
        raise CannotRun("the app did not start:\n" + self.log_path.read_text(errors="replace")[-1500:])

    def request(self, method, path, form=None, session=None, accept="text/html", upload=None):
        """One plain HTTP request (no browser): status, headers, body. `upload` is the text
        of a file that is sent with the fields of the form."""
        headers = {"Accept": accept, "Origin": self.base, "Host": f"localhost:{self.port}"}
        body = None
        if form is not None:
            headers["Content-Type"] = "application/x-www-form-urlencoded"
            body = urllib.parse.urlencode(form)
        if upload is not None:
            mark = secrets.token_hex(16)
            headers["Content-Type"] = f"multipart/form-data; boundary={mark}"
            parts = [(f'name="{name}"', value) for name, value in form.items()]
            parts.append(('name="file"; filename="backup.json"', upload))
            body = "".join(f"--{mark}\r\nContent-Disposition: form-data; {head}\r\n\r\n{value}\r\n"
                           for head, value in parts)
            body = f"{body}--{mark}--\r\n".encode()
        if session:
            headers["Cookie"] = f"session={session}"
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=20)
        try:
            connection.request(method, path, body, headers)
            answer = connection.getresponse()
            return answer.status, answer.headers, answer.read().decode(errors="replace")
        finally:
            connection.close()

    def sends_right_wasm(self):
        """Whether the browser code arrives exactly as it was built."""
        with contextlib.closing(http.client.HTTPConnection("127.0.0.1", self.port, timeout=20)) as c:
            c.request("GET", "/pkg/bocka.wasm")
            return c.getresponse().read() == (self.site / "pkg" / "bocka.wasm").read_bytes()

    def login(self, password):
        """Logs in over HTTP like another device; returns its session token."""
        page = self.request("GET", "/login")[2]
        action = re.search(r'action="(/api/login\w*)"', page)
        if not action:
            raise CheckFailed("no login form in /login")
        form = {"username": "owner", "password": password}
        _, headers, _ = self.request("POST", action[1], form)
        for cookie in headers.get_all("Set-Cookie") or []:
            found = re.match(r"session=([^;]+)", cookie)
            if found:
                return found[1]
        raise CheckFailed("the login over HTTP gave no session cookie")

    def call(self, function, session, **fields):
        """Calls a server function like a page on another device would."""
        # The address ends in a number made by the build; the browser code has it.
        wasm = (self.site / "pkg" / "bocka.wasm").read_bytes()
        path = re.search(rb"/api/%s\d+" % function.encode(), wasm)
        if not path:
            raise CheckFailed(f"no address of {function} in the browser code")
        status, _, body = self.request("POST", path[0].decode(), fields, session, "application/json")
        if status != 200:
            raise CheckFailed(f"{function} over HTTP gave {status}: {body[:200]}")
        return json.loads(body)

    def logged_in(self, session):
        """Whether `session` still opens the home page."""
        status, headers, _ = self.request("GET", "/", session=session)
        if status == 200:
            return True
        if headers.get("Location", "").startswith("/login"):
            return False
        raise CheckFailed(f"unexpected answer to GET /: {status}")


class OtherServer:
    """An ordinary Bocka with its own data, to take backups to and from (--local)."""

    def __init__(self, work, binary, site, tool):
        work.mkdir()
        self.app = App(work, binary, site, Data(work, tool))
        self.password = secrets.token_hex(16)

    def set_up(self):
        """Chooses the password and logs in."""
        self.app.wait_ready()
        action = re.search(r'action="(/api/setup\w*)"', self.app.request("GET", "/setup")[2])
        self.app.request("POST", action[1], {"password": self.password, "repeat": self.password})
        self.session = self.app.login(self.password)

    def restore(self, text):
        """Restores a backup."""
        _, headers, _ = self.app.request("POST", "/settings/restore", {"password": self.password},
                                         self.session, upload=text)
        if not headers.get("Location", "").startswith("/settings?notice=restored"):
            raise CheckFailed(f"the server refused the backup: {headers.get('Location')}")

    def backup(self):
        """Its backup."""
        status, _, text = self.app.request("GET", "/settings/backup.json", session=self.session)
        if status != 200:
            raise CheckFailed(f"the server gave no backup: {status}")
        return text


class Gate:
    """Passes connections on to the app, but holds back its WebAssembly file until
    `open` is called: a slow network, as far as the page can tell."""

    def __init__(self, app):
        self.target = ("127.0.0.1", app.port)
        self.opened = threading.Event()
        self.listener = socket.create_server(("127.0.0.1", 0))
        self.base = f"http://localhost:{self.listener.getsockname()[1]}"

    def __enter__(self):
        threading.Thread(target=self._accept, daemon=True).start()
        return self

    def __exit__(self, *_):
        self.opened.set()
        self.listener.close()

    def open(self):
        self.opened.set()

    def _accept(self):
        with contextlib.suppress(OSError):  # closed at the end
            while True:
                connection = self.listener.accept()[0]
                threading.Thread(target=self._serve, args=(connection,), daemon=True).start()

    def _serve(self, browser):
        """One request per connection: passes it on, then the answer back."""
        with contextlib.suppress(OSError), browser, browser.makefile("rb") as request:
            lines = []
            while (line := request.readline()) not in (b"\r\n", b""):
                lines.append(line)
            if not lines:
                return
            if lines[0].split()[1] == b"/pkg/bocka.wasm":
                self.opened.wait()
            names = {line.split(b":")[0].lower(): line.split(b":", 1)[1] for line in lines[1:]}
            body = request.read(int(names.get(b"content-length", 0)))
            lines = [line for line in lines if not line.lower().startswith(b"connection:")]
            with socket.create_connection(self.target) as app:
                app.sendall(b"".join(lines) + b"Connection: close\r\n\r\n" + body)
                while data := app.recv(1 << 16):
                    browser.sendall(data)


# The look-up functions available to every piece of JavaScript the test runs.
PRELUDE = r"""
const [a, b] = arguments;
// Whether the page's code runs (hydrated), for pages without `data-js`. The router
// then looks at every click that reaches the window. This one is on a link that is
// only made for it: the router reads its target, which is noted, and leaves a link
// with a target alone. The link has no address, so the browser does nothing either.
const codeRuns = () => {
  let read = false;
  const link = document.createElement('a');
  Object.defineProperty(link, 'target', {get: () => { read = true; return '_blank'; }});
  document.body.append(link);
  link.dispatchEvent(new MouseEvent('click', {bubbles: true, cancelable: true}));
  link.remove();
  return read;
};
const value = (id) => document.getElementById(id)?.value;
const all = (css, root = document) => root ? [...root.querySelectorAll(css)] : [];
const seen = (el) => !!el && el.checkVisibility({visibilityProperty: true});
const text = (el) => el ? el.textContent.trim() : '';
// A visible button or link with exactly this text.
const button = (label, root = document) =>
  all('button, a', root).find((el) => seen(el) && text(el) === label);
const dialog = () => document.querySelector('dialog[open]');
// A task row: its own title (not a nested subtask's), its own checkbox.
const titleOf = (li) => li.querySelector(':scope > form button.task-title');
const boxOf = (li) => li?.querySelector(':scope > form input[type=checkbox]');
const rowsIn = (css) => all(css).filter((li) => titleOf(li));
const activeRows = () => rowsIn('.task-list li').filter((li) => !li.closest('.completed-area'));
const doneRows = () => rowsIn('.completed-area li');
const named = (rows, name) => rows.find((li) => text(titleOf(li)) === name);
const active = (name) => named(activeRows(), name);
const done = (name) => named(doneRows(), name);
const names = (rows) => rows.map((li) => text(titleOf(li)));
const parentName = (name) => {
  const up = active(name)?.parentElement.closest('li');
  return up ? text(titleOf(up)) : '';
};
const menuItems = () => all('.context-menu [role=menuitem]');
const menuItem = (label) => menuItems().find((el) => text(el) === label);
const paneLink = (label) => all('#left-pane .pane-list a').find((el) => text(el) === label);
// A tag, by its name without `#`: a view or an event may have the same name.
const paneTag = (label) => all('#left-pane .pane-list a[href*="view=tag:"]').find((el) => text(el) === label);
// The same for an event, whose link also holds its dates.
const paneEvent = (label) => all('#left-pane .pane-list a').find((el) => text(el).startsWith(label));
const paneTagHeading = (label) => text(paneTag(label)?.closest('ul').previousElementSibling);
const options = (id) => {
  const list = document.getElementById(id);
  return seen(list) ? all('[role=option]', list).map(text) : [];
};
"""


class Browser:
    """A headless Firefox with a new profile, driven over Marionette."""

    def __init__(self, work, app):
        self.app = app
        self.base = app.base
        self.errors = []
        self.compile_faults = 0
        self.socket = None
        self.buffer = b""
        self.last_id = 0
        self.downloads = work / "downloads"
        self.downloads.mkdir()
        self.profile = work / "profile"
        home = work / "home"
        self.profile.mkdir()
        home.mkdir()
        preferences = {
            # Port 0: Firefox picks a free one and writes it to a file in the profile.
            "marionette.port": 0,
            # Uncaught errors and console messages of pages go to Firefox's output.
            "browser.dom.window.dump.enabled": True,
            "devtools.console.stdout.content": True,
            # ... but not those of Firefox itself.
            "devtools.console.stdout.chrome": False,
            # Nothing but the page under test: no start page, updates or telemetry.
            "browser.startup.page": 0,
            "browser.startup.homepage_override.mstone": "ignore",
            "browser.shell.checkDefaultBrowser": False,
            "browser.aboutwelcome.enabled": False,
            "app.normandy.enabled": False,
            "app.update.disabledForTesting": True,
            "datareporting.policy.dataSubmissionEnabled": False,
            "toolkit.telemetry.server": "",
            "extensions.update.enabled": False,
            "extensions.getAddons.cache.enabled": False,
            "network.captive-portal-service.enabled": False,
            "network.connectivity-service.enabled": False,
            "services.settings.server": "data:,#remote-settings-dummy/v1",
            "browser.safebrowsing.update.enabled": False,
            "signon.rememberSignons": False,
            "ui.prefersReducedMotion": 1,
            # Files are saved in the directory of this run, without a question.
            "browser.download.folderList": 2,
            "browser.download.dir": str(self.downloads),
            "browser.download.alwaysOpenPanel": False,
        }
        (self.profile / "user.js").write_text(
            "".join(f'user_pref("{k}", {json.dumps(v)});\n' for k, v in preferences.items())
        )
        # A time zone where it is about noon now, so "today" can't change during a run.
        ahead = 12 - datetime.datetime.now(datetime.timezone.utc).hour
        zone = f"Etc/GMT{-ahead:+d}" if ahead else "Etc/UTC"
        environment = {
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "HOME": str(home),
            "TMPDIR": str(home),
            "LANG": "C.UTF-8",
            "TZ": zone,
            "MOZ_CRASHREPORTER_DISABLE": "1",
        }
        if "LOCAL_ONLY" in app.environment:
            environment["MOZ_REMOTE_ALLOW_SYSTEM_ACCESS"] = "1"  # for `set_zone`
        self.log_path = work / "firefox.log"
        self.log_read = 0
        command = ["firefox", "--headless", "--marionette", "--no-remote"]
        with open(self.log_path, "wb") as log:
            self.process = subprocess.Popen(
                [*command, "--profile", str(self.profile)], cwd=home, env=environment,
                start_new_session=True, stdin=subprocess.DEVNULL, stdout=log, stderr=log,
            )

    # -- protocol: "<length>:<JSON>", commands [0, id, name, parameters],
    #    answers [1, id, error, result]

    def connect(self):
        """Connects to Firefox once it is up, and opens a session."""
        port_file = self.profile / "MarionetteActivePort"
        deadline = time.monotonic() + 40
        while self.socket is None:
            if self.process.poll() is not None or time.monotonic() > deadline:
                log = self.log_path.read_text(errors="replace")[-1500:]
                raise CannotRun("Firefox did not start:\n" + log)
            with contextlib.suppress(OSError, ValueError):
                port = int(port_file.read_text())
                self.socket = socket.create_connection(("127.0.0.1", port), timeout=60)
            time.sleep(POLL)
        self._receive()  # the greeting
        self.command("WebDriver:NewSession", {"strictFileInteractability": False})
        self.command("WebDriver:SetTimeouts", {"implicit": 0, "pageLoad": 30000, "script": 10000})
        self.resize(1200, 900)

    def _receive(self):
        while True:
            length, colon, rest = self.buffer.partition(b":")
            if colon and len(rest) >= int(length):
                self.buffer = rest[int(length):]
                return json.loads(rest[: int(length)])
            data = self.socket.recv(1 << 16)
            if not data:
                raise CannotRun("Firefox closed the connection")
            self.buffer += data

    def command(self, name, parameters=None):
        """Sends one command and returns its result."""
        self.last_id += 1
        message = json.dumps([0, self.last_id, name, parameters or {}]).encode()
        self.socket.sendall(b"%d:%s" % (len(message), message))
        while True:
            _, number, error, result = self._receive()
            if number == self.last_id:
                break
        if error:
            raise MarionetteError(error["error"], error["message"])
        return result["value"] if isinstance(result, dict) and "value" in result else result

    # -- looking at the page

    def js(self, expression, *args):
        """The value of a JavaScript expression (with the PRELUDE's functions)."""
        script = f"{PRELUDE}\nreturn ({expression});"
        return self.command("WebDriver:ExecuteScript", {"script": script, "args": list(args)})

    def wait(self, what, expression, *args, timeout=TIMEOUT):
        """Waits until the expression is true; returns its value."""
        deadline = time.monotonic() + timeout
        while True:
            last = None
            try:
                value = self.js(expression, *args)
                if value:
                    return value
            except MarionetteError as error:
                # A page that is being replaced; a mistake in the test shows in `last`.
                last = str(error).splitlines()[0]
            if time.monotonic() > deadline:
                raise CheckFailed(f"not within {timeout:g} s: {what}" + (f" ({last})" if last else ""))
            time.sleep(POLL)

    def wait_equal(self, what, expected, expression, *args, timeout=TIMEOUT):
        """Waits until the expression equals `expected`; a failure shows its value."""
        try:
            self.wait(what, f"JSON.stringify({expression}) === JSON.stringify(b)",
                      args[0] if args else None, expected, timeout=timeout)
        except CheckFailed as error:
            found = self.js(expression, *args)
            raise CheckFailed(f"{error}: expected {expected!r}, found {found!r}") from None

    def settle(self):
        """Gives the page time to draw what the last input changed, before a check that
        something did not happen."""
        self.js("new Promise((done) => setTimeout(() => requestAnimationFrame(() => setTimeout(() => done(true))), 50))")

    def expect(self, what, expression, *args):
        """Checks now, without waiting."""
        if not self.js(expression, *args):
            raise CheckFailed(what)

    def wait_path(self, pattern):
        """Waits until path and query of the address match the pattern completely."""
        self.wait(f"the address matches {pattern}",
                  "new RegExp('^(?:' + a + ')$').test(location.pathname + location.search)", pattern)

    # -- input

    def _on_element(self, what, expression, args, act):
        """Waits for an element and acts on it; again if it was replaced meanwhile.

        The list is drawn anew after every save. These errors all come before any
        input was sent, so trying again never clicks twice.
        """
        deadline = time.monotonic() + TIMEOUT
        again = {"stale element reference", "element click intercepted", "no such element",
                 "element not interactable", "move target out of bounds"}
        while True:
            element = self.wait(what, expression, *args)
            try:
                return act(element)
            except MarionetteError as error:
                if error.kind not in again or time.monotonic() > deadline:
                    raise CheckFailed(f"{what}: {str(error).splitlines()[0]}") from None
            time.sleep(POLL)

    def click(self, what, expression, *args):
        """A left click of the mouse on the element the expression gives."""
        self._on_element(what, expression, args, lambda element: self.command(
            "WebDriver:ElementClick", {"id": element[ELEMENT]}))

    def type(self, what, expression, keys):
        """Focuses the field and types at its end."""
        self._on_element(what, expression, (), lambda element: self.command(
            "WebDriver:ElementSendKeys", {"id": element[ELEMENT], "text": keys}))

    def press(self, *keys):
        """Presses keys together (Shift, F10) wherever the focus is."""
        actions = [{"type": "keyDown", "value": key} for key in keys]
        actions += [{"type": "keyUp", "value": key} for key in reversed(keys)]
        self.command("WebDriver:PerformActions",
                     {"actions": [{"type": "key", "id": "keyboard", "actions": actions}]})

    def pointer(self, actions, kind="mouse"):
        """Sends pointer input (moves, presses, pauses)."""
        source = {"type": "pointer", "id": kind, "parameters": {"pointerType": kind}}
        self.command("WebDriver:PerformActions", {"actions": [{**source, "actions": actions}]})

    def right_click(self, what, expression, *args):
        """A right click on the element; waits until the context menu has focus."""
        def act(element):
            self.command("WebDriver:ExecuteScript", {
                "script": "arguments[0].scrollIntoView({block: 'nearest'})", "args": [element]})
            self.pointer([
                {"type": "pointerMove", "origin": element, "x": 0, "y": 0, "duration": 0},
                {"type": "pointerDown", "button": 2},
                {"type": "pointerUp", "button": 2},
            ])
        self._on_element(what, expression, args, act)
        self.wait("the context menu is open", "menuItems().includes(document.activeElement)")

    def choose(self, label):
        """Clicks an item of the open context menu."""
        self.click(f"menu item {label}", "menuItem(a)", label)

    # -- pages

    def go(self, path="/?view=all"):
        """Loads a page of the app and waits until its code runs (hydration)."""
        self.command("WebDriver:Navigate", {"url": self.base + path})
        self.hydrated()

    def reload(self):
        """Reloads: what is shown now was stored, and is what the server has."""
        self.command("WebDriver:Refresh")
        self.hydrated()

    def hydrated(self):
        """Waits until the page's code runs, and, while there is a server, until the page has
        synced; loads it again after a compile fault."""
        # The page starts empty: the pane comes with the first list, and the style also late
        # (`the_document_has_the_stylesheet` in src/auth/tests/local.rs).
        here = ("document.querySelector('.home-layout[data-js]') && document.getElementById('left-pane')"
                " && [...document.styleSheets].some((sheet) => sheet.href)")
        deadline = time.monotonic() + TIMEOUT
        while time.monotonic() < deadline:
            with contextlib.suppress(CheckFailed):
                self.wait("the page is hydrated", here, timeout=0.5)
                return self.synced()
            if self.compile_fault():
                self.command("WebDriver:Refresh")
                deadline = time.monotonic() + TIMEOUT
        raise CheckFailed(f"not within {TIMEOUT:g} s: the page is hydrated")

    def synced(self):
        """Syncs now, and waits until nothing is left to send and the page shows what came.
        Without a server that runs there is nothing to wait for."""
        if "LOCAL_ONLY" in self.app.environment or not self.app.process:
            return
        # A sync that is on its way when the window gets the focus is followed by another:
        # that one has everything. Its answer is taken over when `synced_at` is later than it
        # (the scenarios can change the clock of the page, but not `performance`).
        start = self.js("(performance.clearResourceTimings(), window.dispatchEvent(new Event('focus')), performance.now())")
        self.wait("the page has synced", SYNCED, start)
        self.settle()

    def set_zone(self, name):
        """Lets the pages of this tab be in another time zone (--local); "" ends that."""
        self.command("Marionette:SetContext", {"value": "chrome"})
        try:
            self.command("WebDriver:ExecuteScript", {"script": """
                const window = Services.wm.getMostRecentWindow('navigator:browser');
                window.gBrowser.selectedBrowser.browsingContext.timezoneOverride = arguments[0];
            """, "args": [name]})
        finally:
            self.command("Marionette:SetContext", {"value": "content"})
        if name:
            self.wait_equal("the time zone", name, "Intl.DateTimeFormat().resolvedOptions().timeZone")

    def resize(self, width, height):
        self.command("WebDriver:SetWindowRect", {"width": width, "height": height})

    def screenshot(self, name):
        """Saves a screenshot of the window; returns its path."""
        SHOTS.mkdir(parents=True, exist_ok=True)
        stamp = time.strftime("%Y%m%d-%H%M%S")
        path = SHOTS / f"{stamp}-{re.sub(r'[^a-z0-9]+', '-', name.lower())[:60].strip('-')}.png"
        image = self.command("WebDriver:TakeScreenshot", {"full": False})
        path.write_bytes(base64.b64decode(image))
        return path

    def read_errors(self):
        """Adds the new uncaught errors and console errors of pages to `errors`."""
        log = self.log_path.read_bytes()[self.log_read:]
        # Only whole lines; the rest of the last one comes with the next look.
        log = log[: log.rfind(b"\n") + 1]
        self.log_read += len(log)
        # Errors in Firefox's own code have resource:, chrome: or moz- addresses.
        own = re.compile(r"JavaScript error: (resource:|chrome:|moz-|,)")
        wanted = re.compile(r"JavaScript error: |console\.(error|assert): ")
        # A panic's stack of bare WebAssembly addresses is left out.
        self.errors += [
            line.split("\\n\\nStack:")[0][:400]
            for line in log.decode(errors="replace").splitlines()
            if wanted.match(line) and not own.match(line)
        ]

    def compile_fault(self):
        """Whether Firefox just failed to compile code that is known to be good.

        About once in 1000 page loads (seen with Firefox 162 and a debug build of
        32 MB) Firefox calls the WebAssembly file invalid, each time at another place,
        although it compiled the same file before and after. The cause is not known (a
        bug in Firefox, or faulty memory in the computer). If the server still sends
        exactly the built file, the app is not to blame: that is printed as a WARNING
        and the page may be loaded again. It is forgiven once per run, so a build that
        is really broken fails.
        """
        self.read_errors()
        faults = [e for e in self.errors if "CompileError: wasm validation error" in e]
        if not faults or self.compile_faults or not self.app.sends_right_wasm():
            return False
        self.compile_faults += 1
        self.errors.remove(faults[0])
        print(f"WARNING: Firefox could not compile the app's code, page loaded again  [{faults[0]}]")
        return True

    def page_errors(self):
        """Uncaught errors and console errors of pages since the last call."""
        self.compile_fault()
        errors, self.errors = self.errors, []
        return errors


# Whether a sync that started after `a` (performance.now()) is done and nothing waits.
SYNCED = """((entry) => entry && new Promise((done, fail) => {
    const answered = Date.now() - performance.now() + entry.responseEnd;
    const request = indexedDB.open('bocka');
    request.onerror = () => fail(request.error);
    request.onsuccess = () => {
        const records = request.result.transaction('records').objectStore('records');
        const states = records.getAll(IDBKeyRange.bound(['sync_state'], ['sync_state', []]));
        const waiting = records.count(IDBKeyRange.bound(['sync_queue'], ['sync_queue', []]));
        waiting.onsuccess = () => {
            request.result.close();
            const at = states.result.map((text) => JSON.parse(text).synced_at / 1000)[0];
            done(waiting.result === 0 && at >= answered - 5);
        };
    };
}))(performance.getEntriesByType('resource').find((entry) =>
    entry.name === location.origin + '/sync' && entry.startTime >= a && entry.responseEnd))"""


# ---- running steps and scenarios ----------------------------------------------


class Run:
    """The state of one run: the app, the browser, the results."""

    def __init__(self, app, browser, data, undo):
        self.app = app
        self.undo = undo
        self.data = data
        self.b = browser
        self.password = secrets.token_hex(16)
        self.scenario = ""
        self.failures = 0
        self.known = 0
        self.passed = 0
        self.second_run = None

    def result(self, word, text):
        print(f"{word:<9} {self.scenario:<13} {text}", flush=True)

    def fail(self, text, reason):
        self.failures += 1
        self.result("FAIL", f"{text}  [{reason}]")

    @contextlib.contextmanager
    def step(self, text, known_bug=None):
        """One checked step. `known_bug` is the description of a bug in the app that
        makes it fail: it is then reported as KNOWN BUG and the scenario goes on."""
        try:
            yield
        except (CheckFailed, MarionetteError) as error:
            reason = " ".join(str(error).split())[:400]
            if known_bug:
                self.known += 1
                self.result("KNOWN BUG", f"{text}  [{known_bug}: {reason}]")
                return
            self.fail(text, reason)
            with contextlib.suppress(MarionetteError):
                print(f"          screenshot: {self.b.screenshot(f'{self.scenario} {text}')}")
                if self.second_run:
                    print(f"          second device: {self.second_run.b.screenshot(f'{self.scenario} second {text}')}")
            raise StopScenario from None
        self.passed += 1
        self.result("PASS", text + ("  (known bug not seen this time: once it is fixed, remove its mark)" if known_bug else ""))

    def run(self, name, scenario):
        """Runs one scenario; returns whether it got to its end."""
        self.scenario = name
        complete = True
        try:
            self.data.age_records()
            scenario(self)
        except StopScenario:
            complete = False
            print(f"          the rest of {name} was left out")
        except (CheckFailed, MarionetteError) as error:
            # Between two steps: preparing the data for the next one.
            complete = False
            self.fail("preparing a step", " ".join(str(error).split())[:400])
            with contextlib.suppress(MarionetteError):
                print(f"          screenshot: {self.b.screenshot(name)}")
        # An error can be the reason for a failed step, so it is always looked at.
        self.look_for_errors()
        return complete

    def look_for_errors(self):
        """Fails if pages had uncaught or console errors since the last look."""
        errors = self.b.page_errors()
        if self.second_run:
            errors += self.second_run.b.page_errors()
        if errors:
            self.fail("no errors in the browser console", " | ".join(errors[:3]))

    # -- what several scenarios do

    def add_task(self, title):
        """Types a task into the create form and presses Enter; waits for its row
        and the emptied field. Tags (typed as `#word`) are not part of the title."""
        shown = re.sub(r"\s*#\S+", "", title)
        self.b.type("the create field", "document.getElementById('title')", title)
        if "#" in title:
            # Enter before the tag list is there is a step of its own in `tags`.
            self.b.wait("the tag list", "options('title-tag-list').length")
        self.b.press(ENTER)
        self.b.wait(f"a row for {shown!r}", "active(a)", shown)
        self.b.wait_equal("the create field is empty", "", "document.getElementById('title').value")

    def in_new_tag(self, tag, *titles):
        """Opens the view of a new tag with these tasks in it, so the scenario sees
        only its own tasks."""
        self.b.go()
        self.add_task(f"{titles[0]} #{tag}")
        self.b.click(f"the tag {tag} in the pane", "paneTag(a)", tag)
        self.b.wait_path("/[?]view=tag:[0-9a-f-]{36}")
        self.b.wait_equal("only the first task is listed", [titles[0]], "names(activeRows())")
        for title in titles[1:]:
            self.add_task(title)

    def open_task(self, title):
        """Clicks a title and waits for the loaded dialog, its title field focused."""
        self.b.click(f"the title {title!r}", "titleOf(active(a) || done(a))", title)
        self.b.wait_equal("the dialog shows the task", title,
                          "document.activeElement.id === 'detail-title' && document.activeElement.value")

    def saved(self):
        """Waits until the open dialog says that the last change is saved."""
        self.b.wait_equal("the status line says Saved", "Saved", "text(dialog()?.querySelector('.status-line'))")

    def close_dialog(self):
        """Presses Escape and waits until no dialog is open."""
        self.b.press(ESCAPE)
        self.b.wait("the dialog is closed", "!dialog()")

    def call(self, function, session, **fields):
        """[`App.call`] of another device, once the server has the changes of this browser.
        What it changes is here after the next sync ([`Browser.synced`], or a new page)."""
        if self.b.js("!!document.querySelector('.home-layout[data-js]')"):
            self.b.synced()
        return self.app.call(function, session, **fields)

    def tag_picker(self, prefix, tag, creates):
        """Opens the "+" list of the open dialog and closes it again: its text and its
        entries offer a new tag only where `creates` says that one can be made (TA001).
        `tag` is a tag that is there, and no other tag starts with its name."""
        b, field, entries = self.b, f"document.getElementById('{prefix}-input')", f"options('{prefix}-list')"
        hint = "Find or create a tag" if creates else "Find a tag"
        b.click("the + button", "dialog().querySelector('.tag-add')")
        b.wait_equal("the text in the field and its label", [hint, hint],
                     f"seen({field}) && [{field}.placeholder, {field}.getAttribute('aria-label')]")
        b.type("the tag field", field, tag)
        b.wait_equal("the tag that is there", [tag], entries)
        # The list keeps the tag until the next search has answered, so an empty list
        # is that answer, and the tag that comes back shows that the search works.
        b.type("the tag field", field, "q")
        b.wait_equal("the entries for an unknown name", [f"Create new tag {tag}q"] if creates else [], entries)
        b.expect("the field is still open", f"seen({field})")
        b.press(BACKSPACE)
        b.wait_equal("the tag is back", [tag], entries)
        b.press(ESCAPE)
        b.wait("the field is closed and the dialog is not", f"dialog() && !seen({field})")

    def second(self):
        """A second device: a [`Run`] with a browser of its own that is logged in. It starts
        when a scenario asks for it, and stays."""
        if not self.second_run:
            work = self.app.work / "second"
            work.mkdir()
            browser = Browser(work, self.app)
            self.undo.append(lambda: stop_group(browser.process))
            browser.connect()
            self.second_run = Run(self.app, browser, self.data, self.undo)
            self.second_run.password = self.password
        two = self.second_run
        two.b.command("WebDriver:Navigate", {"url": self.app.base + "/"})
        two.b.wait("a page", "/^[/](login.*)?$/.test(location.pathname)")
        if two.b.js("location.pathname !== '/'"):
            two.fill_password("password")
            two.b.press(ENTER)
            two.b.wait_path("/")
        two.b.hydrated()
        return two

    def reload_page(self):
        """Reloads like the button of the browser. `Browser.reload` can't be used without a
        server: that one doesn't ask the service worker."""
        self.b.js("void (window.__before = true, location.reload())")
        self.b.wait("a new page", "!window.__before")
        self.b.hydrated()

    def tag_handle(self, tag):
        """The handle of a tag in the pane, for requests over HTTP."""
        return self.b.wait(f"the tag {tag} in the pane", "paneTag(a)?.href.split('tag:')[1]", tag)

    def add_view(self, session, name, tag_handles, **conditions):
        """Creates a custom view over HTTP."""
        self.data.age_records()
        fields = dict.fromkeys(["start_from", "start_to", "due_from", "due_to", "window_basis", "window_days"], "")
        fields |= {"name": name, "tags": tag_handles, "match_mode": "any"} | conditions
        return self.call("create_view", session, **fields)["id"]

    def add_event(self, session, name, tag_handles, start="2031-05-01", end="2031-05-04"):
        """Creates an event over HTTP; returns its handle."""
        self.data.age_records()
        return self.call("create_event", session, name=name, tags=tag_handles, pauses="",
                             start_date=start, end_date=end)["id"]

    def replace_text(self, what, field_id, new):
        """Selects all text of a field and types over it."""
        field = f"document.getElementById('{field_id}')"
        self.b.click(what, field)
        self.b.press(CONTROL, "a")
        self.b.type(what, field, new)

    def pick_date(self, field, date):
        """Picks a day in a calendar of the open dialog: of the month it opens on, or of the
        one before or after."""
        b = self.b
        b.click(f"the {field} button", f"document.getElementById('{field}_button')")
        day = "dialog().querySelector(`.calendar-day[aria-label=\"${a}\"]`)"
        b.wait("the calendar", "dialog().querySelector('.calendar')")
        if not b.js(day, date.isoformat()):
            # The calendar opens on the month of the date in the field.
            first = b.js("dialog().querySelector('.calendar-day').ariaLabel")
            way = "Previous month" if date.isoformat() < first else "Next month"
            b.click(way, "dialog().querySelector(`.calendar [aria-label=\"${a}\"]`)", way)
        b.click(f"the day {date}", day, date.isoformat())
        b.wait("the calendar is closed", "!dialog().querySelector('.calendar')")

    def fill_password(self, *fields, password=None):
        """Types the owner's password (or `password`) into the fields, once the code
        of the page runs."""
        self.b.wait("the code of the page runs", "codeRuns()")
        for field in fields:
            self.replace_text(f"the field {field}", field, password or self.password)

    def refused(self, error, *fields, timeout=TIMEOUT):
        """Presses Enter; the page must show the error and empty the fields."""
        self.b.press(ENTER)
        self.b.wait_equal("the error text", error, "text(document.querySelector('.error-banner'))")
        self.b.wait_equal("the fields", [""] * len(fields), "a.map(value)", fields, timeout=timeout)


class LocalRun(Run):
    """A run without a server's data (--local). `builds` is what another server needs."""

    def __init__(self, app, browser, data, builds, undo):
        super().__init__(app, browser, data, undo)
        self.builds = builds
        data.browser = browser

    def away(self):
        """Closes the app: opens an address without its code, where the records can still
        be reached."""
        self.b.command("WebDriver:Navigate", {"url": self.b.base + "/healthz"})

    def records(self):
        """Every stored record."""
        return self.b.js(RECORDS)

    def downloads(self):
        """The saved files."""
        return list(self.data.downloads.iterdir())

    def download(self):
        """Presses "Download backup" on this page; returns the text of the file."""
        self.data.forget_downloads()
        self.b.click("Download backup", "button('Download backup')")
        text = self.data.wait_download()
        self.data.forget_downloads()
        return text

    def new_backup(self):
        """A backup of what is stored now."""
        self.b.go("/settings")
        return self.download()

    def restore(self, text):
        """Restores a file with this text in the settings; waits for the page after it."""
        file = self.app.work / "restore.json"
        file.write_text(text)
        self.b.command("WebDriver:Navigate", {"url": self.b.base + "/settings"})
        self.b.type("the file field", "document.getElementById('restore-file')", str(file))
        self.b.js("void (window.__before = true)")
        self.b.click("Restore", "button('Restore')")
        self.b.wait("the page after it", "!window.__before && document.querySelector('.error-banner, .notice-banner')")

    @contextlib.contextmanager
    def second_tab(self, path):
        """Opens the page in a second tab and goes there; gives a function that goes to the
        other of the two. The first tab is shown again at the end."""
        b = self.b
        here = b.command("WebDriver:GetWindowHandle")
        there = b.command("WebDriver:NewWindow", {"type": "tab"})["handle"]
        order = [here, there]

        def switch():
            order.reverse()
            b.command("WebDriver:SwitchToWindow", {"handle": order[1]})

        b.command("WebDriver:SwitchToWindow", {"handle": there})
        try:
            b.go(path)
            yield switch
        finally:
            b.command("WebDriver:SwitchToWindow", {"handle": there})
            b.command("WebDriver:CloseWindow")
            b.command("WebDriver:SwitchToWindow", {"handle": here})

    @contextlib.contextmanager
    def other_server(self):
        """An ordinary Bocka that runs inside the block."""
        server = OtherServer(self.app.work / "other", *self.builds)
        self.undo.append(server.app.stop)
        try:
            server.set_up()
            yield server
        finally:
            server.app.stop()


# ---- scenarios ----------------------------------------------------------------

# What the page says about the sync.
NOTICE = "text(document.querySelector('.notice-banner.sync-notice'))"
UNREACHABLE = "The server can't be reached. {} to be sent."
# Every record in the browser: "table key" to its text.
RECORDS = """new Promise((done, fail) => {
    const request = indexedDB.open('bocka');
    request.onerror = () => fail(request.error);
    request.onsuccess = () => {
        const found = {};
        const work = request.result.transaction('records');
        work.objectStore('records').openCursor().onsuccess = (event) => {
            const cursor = event.target.result;
            if (!cursor) return;
            found[cursor.key.join(' ')] = cursor.value;
            cursor.continue();
        };
        work.oncomplete = () => { request.result.close(); done(found); };
    };
})"""
# The files that the service worker has stored: path to text.
STORED = """(async () => {
    const found = {};
    for (const name of await caches.keys()) {
        const cache = await caches.open(name);
        for (const request of await cache.keys()) {
            found[new URL(request.url).pathname] = await (await cache.match(request)).text();
        }
    }
    return found;
})()"""


def sees_errors(b):
    """Checks that errors of a page get into `Browser.errors`."""
    page = "<script>console.error('probe-console');throw new Error('probe-uncaught')</script>"
    b.command("WebDriver:Navigate", {"url": "data:text/html," + urllib.parse.quote(page)})
    found, deadline = "", time.monotonic() + TIMEOUT
    while not ("probe-console" in found and "probe-uncaught" in found):
        if time.monotonic() > deadline:
            raise CheckFailed(f"Firefox did not report them: {found!r}")
        found += "\n".join(b.page_errors())
        time.sleep(POLL)


def setup(t):
    """First-run setup and login (AU006, AU002)."""
    b = t.b
    with t.step("the error collector sees an uncaught error and a console error"):
        sees_errors(b)
    with t.step("a new instance asks for a password, and Enter opens the home page"):
        b.command("WebDriver:Navigate", {"url": t.app.base + "/"})
        b.wait_path("/setup")
        t.fill_password("password", "repeat")
        b.press(ENTER)
        b.wait_path("/")
        b.hydrated()
    with t.step("without the session the login page opens; a wrong password is refused and the field emptied"):
        b.command("WebDriver:DeleteAllCookies")
        b.command("WebDriver:Navigate", {"url": t.app.base + "/"})
        b.wait_path("/login.*")
        t.fill_password("password", password="not the password")
        t.refused("Invalid password.", "password")
    with t.step("a second wrong password in a row empties the field too"):
        t.fill_password("password", password="also not the password")
        t.refused("Invalid password.", "password", timeout=3)
    with t.step("the right password logs in, also after a reload"):
        t.fill_password("password")
        b.press(ENTER)
        b.wait_path("/")
        b.reload()
        b.wait_path("/")
    with t.step("a password typed before the page's code runs is kept and logs in"):
        b.command("WebDriver:DeleteAllCookies")
        with Gate(t.app) as gate:
            # Not Navigate, which waits for the file that is held back.
            b.js("void (location.href = a)", gate.base + "/login")
            b.wait("the login page", "location.origin === a && document.getElementById('password')", gate.base)
            b.type("the password", "document.getElementById('password')", t.password)
            b.expect("the code does not run yet", "!codeRuns()")
            gate.open()
            b.wait("the code of the page runs", "codeRuns()")
            b.expect("the typed password is still there", "value('password') === a", t.password)
            b.press(ENTER)
            b.wait_path("/")
            b.hydrated()
            b.go()  # the app itself again; the cookie is valid there too


def create(t):
    """Creating tasks (TK001)."""
    b = t.b
    b.go()
    with t.step("Enter creates a task and empties the field"):
        t.add_task("Plain task")
        b.reload()
        b.wait_equal("exactly one row", 1, "activeRows().filter((li) => text(titleOf(li)) === 'Plain task').length")
        b.expect("the new task has no due date", "!active('Plain task').querySelector('.task-due')")
    with t.step("a date picked in the calendar is saved with the task"):
        b.type("the create field", "document.getElementById('title')", "Task with a date")
        b.click("the calendar button", "document.getElementById('date-popover-button')")
        b.click("the due date field", "document.getElementById('due_date_button')")
        today = b.wait("today in the calendar", "document.querySelector('.calendar-day.today')?.ariaLabel")
        # The 15th of next month: exists in every month, and tests the month buttons.
        b.click("the next month", "document.querySelector('.calendar [aria-label=\"Next month\"]')")
        year, month = int(today[:4]), int(today[5:7])
        year, month = (year, month + 1) if month < 12 else (year + 1, 1)
        date = f"{year}-{month:02}-15"
        shown = date if date[:4] != today[:4] else date[5:]
        b.click(f"the day {date}", "document.querySelector(`.calendar-day[aria-label=\"${a}\"]`)", date)
        b.wait_equal("the field shows the date", shown, "text(document.getElementById('due_date_button'))")
        b.wait("the calendar is closed", "!document.querySelector('.calendar')")
        b.type("the create field", "document.getElementById('title')", ENTER)
        b.wait("the new row", "active('Task with a date')")
        b.reload()
        b.wait_equal("the row shows the date", shown, "text(active('Task with a date').querySelector('.task-due'))")


def check(t):
    """Checking tasks (TK003) and checkbox versus title (TK004)."""
    b = t.b
    t.in_new_tag("checking", "First", "Second", "Third")
    b.reload()
    first, *rest = b.js("names(activeRows())")
    state = "[names(activeRows()), names(doneRows()), activeRows().some((li) => boxOf(li).checked)]"
    with t.step("checking the first task completes it; the next one is not shown checked"):
        # Regression: the next task took over the row and its ticked checkbox.
        b.click("the first checkbox", "boxOf(active(a))", first)
        b.wait("the task is under Completed today", "done(a)", first)
        b.wait_equal("[active, completed, an active row is ticked]", [rest, [first], False], state)
        b.expect("the completed task is ticked", "boxOf(done(a)).checked", first)
        b.reload()
        b.wait_equal("the same after a reload", [rest, [first], False], state)
    with t.step("clicking a checkbox does not open the dialog"):
        b.expect("no dialog is open", "!dialog()")
    with t.step("unchecking brings the task back, not ticked"):
        b.click("the completed checkbox", "boxOf(done(a))", first)
        b.wait("the task is active again", "active(a)", first)
        b.wait_equal("[active, completed, an active row is ticked]", [[first, *rest], [], False], state)
        b.reload()
        b.wait_equal("the same after a reload", [[first, *rest], [], False], state)
    with t.step("clicking a title opens the dialog and does not check the task"):
        t.open_task(first)
        t.close_dialog()
        b.reload()
        b.wait_equal("nothing is checked", [[first, *rest], [], False], state)


def repeat(t):
    """A repeating task, "Forever" or "Until" a last day (TK001, TK003, TK004)."""
    b = t.b
    # The "Forever"/"Until" part of a Repeat section, and the calendar in it.
    create_end = "document.querySelector('#date-popover .repeat-end')"
    detail_end = "dialog()?.querySelector('.repeat-end')"
    row_text = "text(active(a)?.querySelector('.task-repeat-text'))"

    def choose(what, select, label):
        b.click(f"{what}: {label}", f"all('option', {select}).find((el) => text(el) === a)", label)

    def chosen(select):
        return f"text({select}?.selectedOptions[0])"

    def day(end, date):
        """Picks a day in the open calendar of `end`, next month if it is not in this one."""
        in_calendar = f"{end}?.querySelector(`.calendar-day[aria-label=\"${{a}}\"]`)"
        if not b.js(in_calendar, date):
            b.click("the next month", f"{end}?.querySelector('.calendar [aria-label=\"Next month\"]')")
        b.click(f"the day {date}", in_calendar, date)

    def start(title):
        """Types a title and gives it today as the due date and a weekly rule."""
        b.type("the create field", "document.getElementById('title')", title)
        b.click("the calendar button", "document.getElementById('date-popover-button')")
        b.click("the due date field", "document.getElementById('due_date_button')")
        today = b.wait("today in the calendar", "document.querySelector('.calendar-day.today')?.ariaLabel")
        b.click("today", "document.querySelector('.calendar-day.today')")
        b.wait("the calendar is closed", "!document.querySelector('.calendar')")
        choose("Repeat", "document.getElementById('due_date_repeat_kind')", "Weekly")
        return datetime.date.fromisoformat(today)

    def short(date, today):
        return date.isoformat() if date.year != today.year else date.isoformat()[5:]

    hint = "text(document.querySelector('#date-popover .repeat-hint'))"
    complete = "Checking it will complete the task."
    b.go()
    with t.step("weekly starts as Forever; Until starts with the due date and opens a calendar"):
        today = start("Until a day")
        week = today + datetime.timedelta(days=7)
        # The 15th of next month is always more than a week away.
        last = (today.replace(day=1) + datetime.timedelta(days=32)).replace(day=15)
        b.wait_equal("the second list", "Forever", chosen(f"{create_end}?.querySelector('select')"))
        b.wait_equal("the hint", f"Next after checking: {short(week, today)}", hint)
        choose("How long", f"{create_end}.querySelector('select')", "Until")
        b.wait("the calendar is open", f"seen({create_end}?.querySelector('.calendar'))")
        b.wait_equal("the last day", f"Last day: {today}", f"{create_end}?.querySelector('.date-value')?.ariaLabel")
        b.wait_equal("the hint", complete, hint)
    with t.step("a picked last day closes the calendar and is in the button and the hint"):
        day(create_end, last.isoformat())
        b.wait("the calendar is closed", "!document.querySelector('.calendar')")
        b.wait_equal("the button", short(last, today), f"text({create_end}?.querySelector('.date-value'))")
        b.wait_equal("the hint", f"Next after checking: {short(week, today)}", hint)
    with t.step("the created task shows its last day, and the form is back at Does not repeat"):
        b.type("the create field", "document.getElementById('title')", ENTER)
        b.wait("the new row", "active('Until a day')")
        shown = f"Every {today:%A} until {last}"
        b.wait_equal("the row text", shown, row_text, "Until a day")
        reset = (f"[{chosen('document.getElementById(`due_date_repeat_kind`)')}, !!{create_end},"
                 " document.querySelector('#date-popover [name=recur_until]').value]")
        b.wait_equal("[Repeat, the second list, the last day] of the form", ["Does not repeat", False, ""], reset)
        b.reload()
        b.wait_equal("the row text after a reload", shown, row_text, "Until a day")
        b.wait_equal("the form after a reload", ["Does not repeat", False, ""], reset)
    in_detail = (f"[{chosen(f'{detail_end}?.querySelector(`select`)')},"
                 f" {detail_end}?.querySelector('.date-value')?.ariaLabel ?? null]")
    with t.step("the dialog shows the last day"):
        t.open_task("Until a day")
        b.wait_equal("[the list, the day]", ["Until", f"Last day: {last}"], in_detail)
    with t.step("Forever in the dialog removes the last day, also after a reload"):
        choose("How long", f"{detail_end}.querySelector('select')", "Forever")
        t.saved()
        b.wait_equal("[the list, the day]", ["Forever", None], in_detail)
        t.close_dialog()
        b.wait_equal("the row text", f"Every {today:%A}", row_text, "Until a day")
        b.reload()
        b.wait_equal("the row text after a reload", f"Every {today:%A}", row_text, "Until a day")
        t.open_task("Until a day")
        b.wait_equal("[the list, the day]", ["Forever", None], in_detail)
    with t.step("Until in the dialog keeps its calendar open after the save"):
        choose("How long", f"{detail_end}.querySelector('select')", "Until")
        t.saved()
        # The answer of the save fills the fields again; give it time to do so.
        time.sleep(0.5)
        b.expect("the calendar is open", f"seen({detail_end}?.querySelector('.calendar'))")
    with t.step("Escape closes only the calendar of Until, the next Escape the dialog"):
        now = (f"[!!dialog(), !!document.querySelector('.calendar'),"
               f" document.activeElement === {detail_end}?.querySelector('.date-value')]")
        if not b.js(f"!!{detail_end}?.querySelector('.calendar')"):
            b.click("the last day", f"{detail_end}?.querySelector('.date-value')")
            b.wait("the calendar", f"{detail_end}?.querySelector('.calendar')")
        b.press(ESCAPE)
        b.settle()
        b.wait_equal("[dialog, calendar, focus on the date button]", [True, False, True], now)
        t.close_dialog()
        t.open_task("Until a day")
        b.wait_equal("the list", "Until", f"({in_detail})[0]")
    with t.step("a last day picked in the dialog is saved"):
        if not b.js(f"!!{detail_end}?.querySelector('.calendar')"):
            b.click("the last day", f"{detail_end}?.querySelector('.date-value')")
        day(detail_end, last.isoformat())
        b.wait_equal("[the list, the day]", ["Until", f"Last day: {last}"], in_detail)
        t.saved()
        t.close_dialog()
        b.reload()
        b.wait_equal("the row text", shown, row_text, "Until a day")
    with t.step("with the due date as the last day, checking completes the task for good"):
        start("Only once")
        choose("How long", f"{create_end}.querySelector('select')", "Until")
        day(create_end, today.isoformat())
        b.wait_equal("the hint", complete, hint)
        b.type("the create field", "document.getElementById('title')", ENTER)
        b.click("its checkbox", "boxOf(active(a))", "Only once")
        state = "[!!active('Only once'), !!done('Only once')]"
        b.wait_equal("[active, completed]", [False, True], state)
        b.reload()
        b.wait_equal("the same after a reload", [False, True], state)
    with t.step("a check before the last day moves the task on"):
        b.click("its checkbox", "boxOf(active(a))", "Until a day")
        b.wait_equal("the new due date", short(week, today), "text(active(a)?.querySelector('.task-due'))", "Until a day")
        b.wait_equal("the row text", shown, row_text, "Until a day")


def calendar(t):
    """Closing a month calendar: Escape and a click on the label (TK001)."""
    b = t.b
    b.go()
    popover = "seen(document.getElementById('date-popover'))"
    month = "document.querySelector('.calendar')"
    due_label = "document.querySelector('#date-popover label[for=due_date_button]')"

    def open_popover():
        b.click("the calendar button", "document.getElementById('date-popover-button')")
        b.wait("the popover", popover)

    def open_calendar(button):
        b.click(f"the button {button}", "document.getElementById(a)", button)
        b.wait("the calendar", month)

    def escape(state, *expected):
        """Presses Escape; afterwards, and once everything is drawn, this is the state."""
        b.press(ESCAPE)
        b.settle()
        b.wait_equal("the state after Escape", list(expected), state)

    def new_event():
        b.click("Create new Event", "button('Create new Event')")
        # Typed over: a dialog closed without creating keeps what was typed in it.
        t.replace_text("the name", "event-name", "Typed name")

    in_form = f"[{popover}, !!{month}, document.activeElement.id]"
    in_event = f"[!!dialog(), value('event-name'), !!{month}, document.activeElement.id]"
    with t.step("Escape closes the calendar in the create form first, the next Escape the dates"):
        open_popover()
        open_calendar("due_date_button")
        escape(in_form, True, False, "due_date_button")
        escape(in_form, False, False, "date-popover-button")
    with t.step("a click on the words Due date opens the calendar, a second click closes it for good"):
        open_popover()
        b.click("the words Due date", due_label)
        b.wait("the calendar", month)
        b.click("the words Due date", due_label)
        b.settle()
        b.wait_equal("[the popover, the calendar]", [True, False], f"[{popover}, !!{month}]")
    both = f"[{popover}, !!{month}]"

    session, numbers = t.app.login(t.password), iter(range(1, 10))

    def open_dates_before_the_list():
        """Opens the dates and the calendar while the answer of a sync is held back that
        brings a task of another device. Then the list is drawn anew."""
        b.reload()
        t.call("create_task", session, title=f"Arrives {(number := next(numbers))}", due_date="", start_date="", view="all")
        b.js("""void (() => {
            const real = window.fetch, held = new Promise((done) => { window.__release = done; });
            window.fetch = (...args) => {
                const answer = real(...args);
                if (args[0] !== '/sync') return answer;
                window.__asked = true;
                return answer.then((found) => held.then(() => found));
            };
            window.dispatchEvent(new Event('focus'));
        })()""")
        b.wait("the page syncs", "window.__asked")
        open_popover()
        open_calendar("due_date_button")
        b.expect("the task is not there yet", "!active(a)", f"Arrives {number}")
        b.js("void window.__release()")
        b.wait("the list is drawn anew", "active(a)", f"Arrives {number}")
        b.settle()
        b.wait_equal("[the dates, the calendar]", [True, True], both, timeout=1)

    def open_again():
        """The dates open again, with no calendar, and the calendar after it."""
        open_popover()
        b.expect("the calendar is not open with them", f"!{month}")
        open_calendar("due_date_button")
        escape(in_form, True, False, "due_date_button")
        escape(in_form, False, False, "date-popover-button")

    with t.step("dates and calendar opened before the answer of a sync arrives stay open, and Escape closes them"):
        b.go()
        t.add_task("In the list")
        open_dates_before_the_list()
        escape(in_form, True, False, "due_date_button")
        escape(in_form, False, False, "date-popover-button")
    with t.step("the same with a press outside, which closes the calendar first; a press inside closes nothing"):
        open_dates_before_the_list()
        b.click("the name of the month", "document.querySelector('.calendar-header strong')")
        b.settle()
        b.wait_equal("[the dates, the calendar] after a press in the calendar", [True, True], both)
        x, y = b.js("((box) => [Math.round(box.x) + 3, Math.round(box.y) + 3])"
                    "(document.getElementById('date-popover').getBoundingClientRect())")
        b.pointer([{"type": "pointerMove", "x": x, "y": y, "duration": 0},
                   {"type": "pointerDown", "button": 0}, {"type": "pointerUp", "button": 0}])
        b.settle()
        b.wait_equal("[the dates, the calendar] after a press beside the calendar", [True, False], both)
        b.click("the heading Views", "paneLink('All').closest('ul').previousElementSibling")
        b.settle()
        b.wait_equal("[the dates, the calendar] after a press outside", [False, False], both)
    with t.step("creating a task closes the dates and the calendar, and they open again"):
        open_popover()
        open_calendar("due_date_button")
        # Like Tab: typing focuses the field without a press, which would close them.
        b.type("the create field", "document.getElementById('title')", "Made with open dates")
        b.expect("they are open at Enter", f"{popover} && !!{month}")
        b.press(ENTER)
        b.wait("the new row", "active('Made with open dates')")
        b.settle()
        b.wait_equal("[the dates, the calendar]", [False, False], both)
        open_again()
    with t.step("switching to another view closes the dates and the calendar, and they open again"):
        open_popover()
        open_calendar("due_date_button")
        # With the keyboard: a press on the link would close them by itself.
        b.js("paneLink('Tomorrow').focus()")
        b.expect("they are open at Enter", f"{popover} && !!{month}")
        b.press(ENTER)
        b.wait("the other view", "paneLink('Tomorrow').ariaCurrent === 'page'")
        b.settle()
        b.wait_equal("[the dates, the calendar]", [False, False], both)
        open_again()
    with t.step("Escape in the event dialog closes only the calendar and keeps the name"):
        b.go()
        new_event()
        open_calendar("event_start_button")
        escape(in_event, True, "Typed name", False, "event_start_button")
    with t.step("the same after a press on an empty part of the calendar"):
        open_calendar("event_start_button")
        b.click("the name of the month", "document.querySelector('.calendar-header strong')")
        b.expect("the focus is not on the date button", "document.activeElement.id !== 'event_start_button'")
        b.expect("the calendar is still open", f"!!{month}")
        escape(in_event, True, "Typed name", False, "event_start_button")
    with t.step("the same with the focus on another field; the next Escape closes the dialog"):
        open_calendar("event_end_button")
        b.press(SHIFT, TAB)
        b.wait_equal("the focus", "event_start_button", "document.activeElement.id")
        b.expect("the calendar is still open", f"!!{month}")
        escape(in_event, True, "Typed name", False, "event_end_button")
        t.close_dialog()
    with t.step("task dialogs opened again and again leave no key listener behind, and Escape still works without errors"):
        b.go()
        t.add_task("Has date fields")
        t.look_for_errors()
        # The date fields of this dialog are made anew each time. Counts the key
        # listeners of the window that are there.
        b.js("""void (() => {
            window.__keys = 0;
            for (const [name, step] of [['addEventListener', 1], ['removeEventListener', -1]]) {
                const real = window[name];
                window[name] = function (kind, ...rest) {
                    if (kind === 'keydown') window.__keys += step;
                    return real.call(window, kind, ...rest);
                };
            }
        })()""")
        counts = []
        for _ in range(4):
            t.open_task("Has date fields")
            open_calendar("detail_due_button")
            escape(f"[!!dialog(), !!{month}, document.activeElement.id]", True, False, "detail_due_button")
            counts.append(b.js("window.__keys"))
            t.close_dialog()
        # A listener left behind by a closed dialog would fail at this key.
        b.press(ESCAPE)
        open_popover()
        open_calendar("due_date_button")
        escape(in_form, True, False, "due_date_button")
        escape(in_form, False, False, "date-popover-button")
        if counts[0] < 1 or len(set(counts)) != 1:
            raise CheckFailed(f"key listeners while the dialog was open, each time: {counts}")
        b.settle()
        errors = b.page_errors()
        if errors:
            raise CheckFailed(errors[0])


def edit(t):
    """The detail dialog with auto-save (TK004) and Markdown (TK005)."""
    b = t.b
    t.in_new_tag("editing", "Old title")
    with t.step("a changed title is saved when the field loses focus"):
        t.open_task("Old title")
        b.press(CONTROL, "a")
        b.type("the title field", "document.getElementById('detail-title')", "New title")
        b.press(TAB)
        t.saved()
    rendered = ("dialog()?.querySelector('.description-rendered strong')?.textContent === 'bold'"
                " && all('.description-rendered li', dialog()).map(text).join() === 'one,two'")
    with t.step("the description is saved on blur and shown as Markdown"):
        b.click("the description", "document.getElementById('detail-description')")
        b.type("the description", "document.getElementById('detail-description')",
               f"Some **bold** text{ENTER}{ENTER}- one{ENTER}- two")
        b.press(TAB)
        b.wait("the rendered description", rendered)
        b.expect("the text area is gone", "!document.getElementById('detail-description')")
    with t.step("Escape closes the dialog; title and description are still there after a reload"):
        t.close_dialog()
        b.wait_equal("the row has the new title", ["New title"], "names(activeRows())")
        b.reload()
        t.open_task("New title")
        b.wait("the rendered description", rendered)
    with t.step("Escape in a changed field saves it too"):
        b.press(END)
        b.type("the title field", "document.getElementById('detail-title')", " again")
        t.close_dialog()
        b.wait_equal("the row has the new title", ["New title again"], "names(activeRows())")
        b.reload()
        b.wait_equal("the same after a reload", ["New title again"], "names(activeRows())")


def actions(t):
    """The actions of a task in its dialog (TK012)."""
    b = t.b
    try:
        t.in_new_tag("laundry", "Hang up")
        session = t.app.login(t.password)
        # The dialog has a second section like this one for the timer.
        section = "document.getElementById('detail-actions-heading')?.parentElement"
        lines = f"all('.action-line', {section})"
        # What the section shows: [title, days] per action.
        shown = f"{lines}.map((li) => all('input', li).map((input) => input.value))"
        title, days = (f"{lines}[%d]?.querySelector('{field}')" for field in (":scope > input", ".action-days input"))
        press = f"all('button', {section}).find((el) => el.ariaLabel === a && !el.disabled)"

        def stored(name="Hang up"):
            """The task as another device reads it."""
            tasks = t.call("list_tasks", session, view="all")["active"]
            handle = next(task["id"] for task in tasks if task["title"] == name)
            return t.call("get_task_detail", session, task=handle)

        def stored_is(*expected):
            """The stored actions, once the page has saved them."""
            t.saved()
            found = [[a["text"], "" if a["days"] is None else str(a["days"])] for a in stored()["actions"]]
            if found != list(expected):
                raise CheckFailed(f"stored actions: expected {expected!r}, found {found!r}")

        def add(number, text, due):
            b.click("Add action", f"button('Add action', {section})")
            b.type("the title", title % number, text)
            b.type("the days", days % number, due + TAB)

        def again(*expected):
            """After a reload the dialog shows these actions."""
            b.reload()
            t.open_task("Hang up")
            b.wait_equal("the actions after a reload", list(expected), shown)

        dry, fold = ["Put away #closet", "1"], ["Fold <b>it</b>", ""]
        b.resize(1200, 1500)
        with t.step("two added actions are saved and there in order after a reload"):
            t.open_task("Hang up")
            b.expect("there are none yet", f"{lines}.length === 0")
            add(0, *dry)
            add(1, *fold)
            stored_is(dry, fold)
            again(dry, fold)
        b.resize(1200, 900)
        with t.step("what is below two actions can be reached in a window 900 pixels high"):
            b.js("void button('Delete', dialog()).scrollIntoView()")
            b.settle()
            b.expect("Delete is inside the window", "button('Delete', dialog()).getBoundingClientRect().bottom <= innerHeight")
        b.resize(1200, 1500)
        with t.step("the arrows move an action, and × removes one; the first can't go up nor the last down"):
            off = f"all('button:disabled', {section}).map((el) => el.ariaLabel)"
            ends = ["Move action 1 up", "Move action 2 down"]
            b.wait_equal("the buttons that are off", ends, off)
            b.click("down", press, "Move action 1 down")
            b.wait_equal("the new order", [fold, dry], shown)
            b.wait_equal("the buttons that are off", ends, off)
            stored_is(fold, dry)
            b.click("up", press, "Move action 2 up")
            b.wait_equal("the old order", [dry, fold], shown)
            b.click("down", press, "Move action 1 down")
            stored_is(fold, dry)
            b.click("remove", press, "Remove action 1")
            b.wait_equal("the other one is left", [dry], shown)
            stored_is(dry)
            again(dry)
        with t.step("a line without a title stays while editing and is not saved"):
            add(1, "", "3")
            stored_is(dry)
            b.wait_equal("it is still there", [dry, ["", "3"]], shown)
            add(2, "Iron", "0")
            stored_is(dry, ["Iron", "0"])
            b.wait_equal("it is still between them", [dry, ["", "3"], ["Iron", "0"]], shown)
            again(dry, ["Iron", "0"])
            b.click("remove", press, "Remove action 2")
            stored_is(dry)
        with t.step("a wrong number of days says so, saves nothing and stays in the field"):
            error = "Not saved: Enter the number of days as a whole number from 0 to 365."
            state = "[text(dialog().querySelector('.status-line')), "
            state += f"seen({section}.querySelector('.field-error'))]"
            for wrong in ("366", "-1", "1.5", "abc"):
                b.click("the days", days % 0)
                b.press(CONTROL, "a")
                b.type("the days", days % 0, wrong + TAB)
                b.wait_equal("[the error, the note at the actions]", [error, True], state)
                b.expect("the typed number is still there", f"({days % 0}).value === a", wrong)
                if [a["days"] for a in stored()["actions"]] != [1]:
                    raise CheckFailed("the stored actions changed")
            b.press(SHIFT, TAB)
            b.press(CONTROL, "a")
            b.type("the days", days % 0, "1" + TAB)
            b.wait_equal("[no error, no note]", ["Saved", False], state)
        with t.step("text typed while another save is answered is kept and saved"):
            add(1, "Fold", "2")
            stored_is(dry, ["Fold", "2"])
            # The answer to the next request arrives when `__answer` is called.
            b.js("""void (window.__fetch = window.fetch, window.fetch = async (...args) => {
                window.fetch = window.__fetch;
                const answer = await window.__fetch(...args);
                await new Promise((done) => { window.__answer = done; });
                return answer;
            })""")
            b.type("the first title", title % 0, " now" + TAB)
            b.wait("the answer is held back", "!!window.__answer")
            b.type("the second title", title % 1, " neatly")
            b.js("void window.__answer()")
            t.saved()
            dry[0] += " now"
            b.wait_equal("both texts", [dry, ["Fold neatly", "2"]], shown)
            b.expect("the cursor is still there", f"document.activeElement === {title % 1}")
            b.press(TAB)
            b.settle()
            stored_is(dry, ["Fold neatly", "2"])
            again(dry, ["Fold neatly", "2"])
        with t.step("Escape in a changed action saves it too"):
            b.type("the title", title % 1, " again")
            t.close_dialog()
            b.settle()
            again(dry, ["Fold neatly again", "2"])
            b.click("remove", press, "Remove action 2")
            stored_is(dry)
            t.close_dialog()
        with t.step("checking creates the task for tomorrow with the tags, unchecking removes it"):
            tomorrow = b.js("((d) => (d.setDate(d.getDate() + 1), d.toLocaleDateString('sv')))(new Date())")
            rows = "[names(activeRows()).sort(), names(doneRows())]"
            for _ in range(2):
                b.click("the checkbox", "boxOf(active('Hang up'))")
                b.wait_equal("[active, completed]", [["Put away now"], ["Hang up"]], rows)
                made = stored("Put away now")
                found = [made["due_date"], [tag["name"] for tag in made["tags"]]]
                if found != [tomorrow, ["closet", "laundry"]]:
                    raise CheckFailed(f"the created task: {found!r}")
                b.click("the completed checkbox", "boxOf(done('Hang up'))")
                b.wait_equal("[active, completed]", [["Hang up"], []], rows)
            b.reload()
            b.wait_equal("the same after a reload", [["Hang up"], []], rows)
            b.expect("its tag is gone", "!paneTag('closet')")
    finally:
        b.resize(1200, 900)


def timers(t):
    """The timer of a task in its dialog, the rows and the popup (TK013)."""
    b = t.b
    try:
        hostile = "<b>Rinse</b>"
        t.in_new_tag("washing", "Wash", hostile)
        session = t.app.login(t.password)
        tasks = t.call("list_tasks", session, view="all")["active"]
        handle = {task["title"]: task["id"] for task in tasks}
        in_row = "text(active(a)?.querySelector('.task-timer-left'))"
        in_dialog = "text(dialog()?.querySelector('.timer-left'))"
        seconds = "((time) => time && time.replace(' left', '').split(':').reduce((sum, part) => sum * 60 + +part, 0))"
        fields = "all('.detail-timer input', dialog()).map((el) => el.value)"
        section = "document.getElementById('detail-timer-actions-heading')?.parentElement"
        title = f"{section}?.querySelector('.action-line > input')"
        popup = "all('.timer-popup .reminder-line').filter(seen)"
        popup_titles = f"{popup}.map((line) => text(line.querySelector('.reminder-title'))).sort()"
        press = f"button(b, {popup}.find((line) => text(line).startsWith('Time is up: ' + a)))"
        b.resize(1200, 1500)

        def set_length(hours, minutes):
            for number, new in enumerate((hours, minutes)):
                field = f"all('.detail-timer input', dialog())[{number}]"
                b.click("the length", field)
                b.press(CONTROL, "a")
                b.press(BACKSPACE)
                b.type("the length", field, new)

        def ends_soon(*titles, after):
            """Starts the timers, lets them end in `after` seconds and loads the page
            again, so it knows when. It isn't touched by this afterwards."""
            for name in titles:
                t.call("start_timer", session, task=handle[name], minutes=5)
            t.data.end_timers(after)
            b.reload()
            for name in titles:
                b.wait(f"the time left of {name}", in_row, name)

        with t.step("a wrong length says so and starts nothing"):
            t.open_task("Wash")
            b.wait_equal("no length yet", ["", ""], fields)
            for hours, minutes in (("", ""), ("0", "0"), ("24", "1"), ("", "1441"), ("x", "5"), ("", "-5")):
                set_length("", "5")
                set_length(hours, minutes)
                b.click("Start", "button('Start', dialog())")
                b.wait_equal(f"the error for {hours!r} h {minutes!r} min",
                             "Not saved: Set the timer to between 1 minute and 24 hours.",
                             "text(dialog().querySelector('.status-line'))")
                b.wait_equal("the error next to the timer",
                             "The timer was not started. It can run from 1 minute to 24 hours.",
                             "text(all('.detail-timer .field-error', dialog()).find(seen))")
                b.settle()
                b.expect("nothing runs", f"!{in_dialog}")
                b.wait_equal("the typed length is kept", [hours, minutes], fields)
        with t.step("Start counts down in the dialog and in the row"):
            set_length("2", "5")
            b.click("Start", "button('Start', dialog())")
            t.saved()
            for what, where in (("the dialog", in_dialog), ("the row", in_row)):
                first = b.wait(f"the time left in {what}", f"{seconds}({where})", "Wash")
                # One second too much at first: see `the_time_left_is_at_most_the_length`.
                if not 7470 <= first <= 7500:
                    raise CheckFailed(f"{what} shows {first} seconds for 2:05:00")
                b.wait(f"{what} counts down", f"{seconds}({where}) <= b - 2", "Wash", first, timeout=5)
            b.expect("no field and no Start while it runs", "!all('.detail-timer input', dialog()).length && !button('Start', dialog())")
        with t.step("Stop ends it in both places; the length is there the next time"):
            b.click("Stop", "button('Stop', dialog())")
            b.wait("the fields", "button('Start', dialog())")
            b.wait("no time in the row", f"!{in_row}", "Wash")
            b.reload()
            b.expect("no time after a reload", f"!{in_row}", "Wash")
            t.open_task("Wash")
            b.wait_equal("the length", ["2", "5"], fields)
            t.close_dialog()
        with t.step("Enter in the hours or the minutes field starts it, and a right length takes the error away"):
            t.open_task("Wash")
            for number, field in enumerate(("hours", "minutes")):
                set_length("0", "0")
                b.press(ENTER)
                b.wait("the error", "seen(dialog().querySelector('.detail-timer .field-error'))")
                set_length("2", "5")
                b.click(f"the {field}", f"all('.detail-timer input', dialog())[{number}]")
                b.press(ENTER)
                b.wait(f"it runs after Enter in the {field}", in_dialog)
                b.click("Stop", "button('Stop', dialog())")
                b.wait("the fields", "button('Start', dialog())")
                b.expect("no error any more", "!all('.detail-timer .field-error', dialog()).some(seen)")
            t.close_dialog()
        with t.step("a device clock that is three hours wrong doesn't matter"):
            t.call("start_timer", session, task=handle["Wash"], minutes=125)
            for hours in (3, -3):
                b.reload()
                b.js("void (window.__now = Date.now, Date.now = () => window.__now.call(Date) + a * 3600000)", hours)
                t.add_task(f"Clock {hours}")  # the timers are read again with the list
                b.wait("the right time left", f"((left) => left > 7400 && left <= 7500)({seconds}({in_row}))", "Wash")
        with t.step("after the device's clock jumps in an open page the time left is right again within seconds"):
            t.call("start_timer", session, task=handle["Wash"], minutes=125)
            b.reload()
            b.wait("the time left", in_row, "Wash")
            b.js("void (window.__now = Date.now, window.__jump = 0, Date.now = () => window.__now.call(Date) + window.__jump)")
            for hours in (-3, 0, 3):
                b.js("void (window.__jump = a * 3600000)", hours)
                time.sleep(4)  # a tick sees the jump, and the server's answer arrives
                b.wait(f"the right time left {hours} hours off",
                       f"((left) => left > 7300 && left <= 7500)({seconds}({in_row}))", "Wash", timeout=2)
        with t.step("the time is up: without touching the page the popup appears and the new task is in the list"):
            t.call("save_task_actions", session, task=handle["Wash"], trigger="timer_ended",
                       actions="create_task\t0\tHang up\ncreate_task\t\tFold")
            ends_soon("Wash", hostile, after=6)
            b.expect("no popup yet", f"!{popup}.length")
            b.expect("no new task yet", "!active('Hang up') && !active('Fold')")
            b.wait_equal("the popup; the hostile title is text", [f"Time is up: {hostile}", "Time is up: Wash"],
                         popup_titles, timeout=25)
            b.expect("no markup from the title", "!document.querySelector('.timer-popup b')")
            b.wait("the new tasks", "active('Hang up') && active('Fold')")
            b.wait("no time left in the rows", "!document.querySelector('.task-timer-left')")
        with t.step("Open shows the task; × closes only its line, also after a reload"):
            b.click("Open", press, "Wash", "Open")
            b.wait_equal("the dialog shows the task", "Wash", "value('detail-title')")
            b.wait("the timer can be started again", "button('Start', dialog())")
            t.close_dialog()
            b.click("×", press, "Wash", "×")
            b.wait_equal("the other line stays", [f"Time is up: {hostile}"], popup_titles)
            b.reload()
            b.wait_equal("the same after a reload", [f"Time is up: {hostile}"], popup_titles)
        with t.step("the popup says why the actions were not run"):
            t.data.refuse_timers()
            b.reload()
            b.wait("the reason", f"{popup}.some((line) => text(line).includes('Its actions were not run: You have reached'))")
            b.click("×", press, hostile, "×")
            b.wait("the popup is gone", "!document.querySelector('.timer-popup')")
        with t.step("an action that is being typed isn't lost when the time is up"):
            ends_soon("Wash", after=9)
            t.open_task("Wash")
            b.type("the action", title, " on the line")
            b.wait_equal("the popup", ["Time is up: Wash"], popup_titles, timeout=25)
            b.wait("the fields of the timer are back", "button('Start', dialog())")
            b.wait_equal("the list has the second round", 2, "names(activeRows()).filter((name) => name === 'Hang up').length")
            b.settle()
            b.expect("the typed text is there", f"({title}).value === 'Hang up on the line'")
            b.expect("the cursor is still there", f"document.activeElement === {title}")
            b.press(TAB)
            t.saved()
            b.reload()
            t.open_task("Wash")
            b.wait("it is saved", f"({title})?.value === 'Hang up on the line'")
            t.close_dialog()
        with t.step("checking a task stops its timer and takes it out of the popup"):
            t.call("start_timer", session, task=handle[hostile], minutes=5)
            b.reload()
            b.wait("the time left", in_row, hostile)
            b.wait_equal("the popup", ["Time is up: Wash"], popup_titles)
            for name in ("Wash", hostile):
                b.click("the checkbox", "boxOf(active(a))", name)
                b.wait("it is checked", "done(a)", name)
            b.wait("no popup and no time left", "!document.querySelector('.timer-popup, .task-timer-left')")
            t.open_task(hostile)
            b.wait("Start is off", "button('Start', dialog())?.disabled")
            t.close_dialog()
    finally:
        b.resize(1200, 900)


def more_actions(t):
    """The actions "Change the title" and "Notify my devices" in the dialog (TK014)."""
    b = t.b
    try:
        t.in_new_tag("machine", "Wash", "Other")
        session = t.app.login(t.password)
        tasks = t.call("list_tasks", session, view="all")["active"]
        handle = next(task["id"] for task in tasks if task["title"] == "Wash")
        create, change, notify = "Create a new task", "Change the title", "Notify my devices"
        section = "document.getElementById('detail-timer-actions-heading')?.parentElement"
        lines = f"all('.action-line', {section})"
        # Per action: its type, then the visible fields.
        shown = (f"{lines}.map((li) => [text(li.querySelector('select').selectedOptions[0]),"
                 " ...all('input', li).filter(seen).map((input) => input.value)])")
        title, days = (f"{lines}[%d]?.querySelector('{field}')" for field in (":scope > input", ".action-days input"))
        note = f"all('p', {section}).filter(seen).map(text)"
        popup = "all('.timer-popup .reminder-title').filter(seen).map(text)"
        field = "value('detail-title')"
        b.resize(1200, 1500)

        def choose(number, kind):
            b.click(f"action {number + 1}: {kind}", f"all('option', {lines}[{number}]).find((el) => text(el) === a)", kind)

        def stored_is(*expected):
            """The stored actions (type, title, days), once the page has saved them."""
            t.saved()
            found = t.call("get_task_detail", session, task=handle)["timer_actions"]
            found = [(a["kind"], a["text"], a["days"]) for a in found]
            if found != list(expected):
                raise CheckFailed(f"stored actions: expected {expected!r}, found {found!r}")

        def opened():
            """Loads the page and opens the task; nobody answers a question about
            notifications, so no push service is asked."""
            b.reload()
            b.js("void (window.__asked = 0, Notification.requestPermission = async () => { window.__asked++; return 'denied'; })")
            t.open_task("Wash")

        def ends_soon(after):
            """The timer ends in `after` seconds; the open page knows that."""
            t.call("start_timer", session, task=handle, minutes=5)
            t.data.end_timers(after)
            b.reload()

        with t.step("each type shows only its own fields, is saved and is there after a reload"):
            opened()
            for number in range(3):
                b.click("Add action", f"button('Add action', {section})")
            b.wait_equal("the new lines", [[create, "", ""]] * 3, shown)
            b.type("the title", title % 0, "Dry")
            b.type("the days", days % 0, "2" + TAB)
            choose(1, change)
            b.wait_equal("the fields", [[create, "Dry", "2"], [change, ""], [create, "", ""]], shown)
            b.type("the new title", title % 1, "Hang up" + TAB)
            b.expect("notifications are not asked for yet", "window.__asked === 0")
            choose(2, notify)
            expected = [[create, "Dry", "2"], [change, "Hang up"], [notify]]
            b.wait_equal("the fields", expected, shown)
            b.wait("notifications are asked for", "window.__asked === 1")
            b.wait("the page says that they are blocked", f"{note}.some((p) => p.startsWith('Notifications are blocked'))")
            stored_is(("create_task", "Dry", 2), ("change_title", "Hang up", None), ("notify", "", None))
            opened()
            b.wait_equal("the same after a reload", expected, shown)
            b.expect("opening asks nothing", "window.__asked === 0")
        with t.step("switching back and forth keeps what was typed and stores only what is shown"):
            choose(0, notify)
            stored_is(("notify", "", None), ("change_title", "Hang up", None), ("notify", "", None))
            b.wait_equal("no days, no hint about days", False, f"{note}.some((p) => p.startsWith('The days'))")
            choose(0, change)
            b.wait_equal("the title is back", [change, "Dry"], f"{shown}[0]")
            stored_is(("change_title", "Dry", None), ("change_title", "Hang up", None), ("notify", "", None))
            choose(0, create)
            b.wait_equal("the days are back", [create, "Dry", "2"], f"{shown}[0]")
            choose(2, change)
            b.wait_equal("an empty title", [change, ""], f"{shown}[2]")
            stored_is(("create_task", "Dry", 2), ("change_title", "Hang up", None))
            choose(2, notify)
            stored_is(("create_task", "Dry", 2), ("change_title", "Hang up", None), ("notify", "", None))
        with t.step("a tag in a new title says so and saves nothing, until it is gone"):
            b.type("the new title", title % 1, " #home" + TAB)
            b.wait_equal("the error", "Not saved: A new title can't have tags. Leave out the words with #.",
                         "text(dialog().querySelector('.status-line'))")
            b.wait("the note at the actions", f"{note}.includes('These actions were not saved.')")
            b.expect("the typed title is still there", f"({title % 1}).value === 'Hang up #home'")
            if t.call("get_task_detail", session, task=handle)["timer_actions"][1]["text"] != "Hang up":
                raise CheckFailed("the stored action changed")
            b.click("the new title", title % 1)
            b.press(CONTROL, "a")
            b.type("the new title", title % 1, "Hang up" + TAB)
            stored_is(("create_task", "Dry", 2), ("change_title", "Hang up", None), ("notify", "", None))
            b.wait("no note", f"!{note}.includes('These actions were not saved.')")
            t.close_dialog()
        with t.step("the timer ends while the dialog is open: the new title is there and in the list"):
            ends_soon(after=8)
            t.open_task("Wash")
            b.expect("no popup yet", f"!{popup}.length")
            b.wait_equal("the title in the dialog", "Hang up", field, timeout=25)
            b.wait("the row and the created task", "active('Hang up') && active('Dry') && !active('Wash')")
            b.wait_equal("the popup", ["Time is up: Hang up"], popup)
            b.expect("the actions are still there", f"{lines}.length === 3")
            t.close_dialog()
        with t.step("a title that is being typed when the timer ends isn't lost"):
            t.call("save_task_actions", session, task=handle, trigger="timer_ended",
                       actions="change_title\t\tFold")
            ends_soon(after=9)
            t.open_task("Hang up")
            b.press(END)
            b.type("the title", "document.getElementById('detail-title')", " socks")
            b.wait_equal("the row changes", True, "!!active('Fold')", timeout=25)
            b.settle()
            time.sleep(1)
            b.expect("the typed title is there", f"{field} === 'Hang up socks'")
            b.expect("the cursor is still there", "document.activeElement.id === 'detail-title'")
            b.press(TAB)
            t.saved()
            b.wait("the list has the typed title", "active('Hang up socks') && !active('Fold')")
            t.close_dialog()
            b.reload()
            b.wait("the same after a reload", "active('Hang up socks')")
        with t.step("checking in the dialog shows the title the check gave; unchecking brings the old one back"):
            t.call("save_task_actions", session, task=handle, trigger="completed",
                       actions="change_title\t\tAll done")
            t.open_task("Hang up socks")
            box = "dialog().querySelector('.detail-done input')"
            b.click("the checkbox", box)
            b.wait_equal("the title in the dialog", "All done", field)
            b.wait("the completed row", "done('All done')")
            b.click("the checkbox", box)
            b.wait_equal("the title in the dialog", "Hang up socks", field)
            b.wait("the active row", "active('Hang up socks')")
            t.close_dialog()
    finally:
        b.resize(1200, 900)


def description(t):
    """Switching between the rendered description and its text (TK005)."""
    b = t.b
    t.in_new_tag("describing", "Described")
    area = "document.getElementById('detail-description')"
    # What the block shows: the bold word, or null while the text area is there.
    bold = "(dialog()?.querySelector('.description-rendered strong')?.textContent ?? null)"
    link = "dialog()?.querySelector('.description-rendered a')"
    source = f"Some **bold** text\n\n[A link]({b.base}/healthz)"
    t.open_task("Described")
    b.type("the description", area, source.replace("\n", ENTER))
    b.press(TAB)
    b.wait_equal("the rendered description", "bold", bold)

    def editing(text):
        """The text area is there with this text and has the focus, caret at the end."""
        b.wait_equal("[the text, the caret]", [text, len(text)],
                     f"document.activeElement === {area} && [{area}.value, {area}.selectionStart]")
        b.expect("the rendered block is gone", "!dialog().querySelector('.description-rendered')")

    with t.step("Edit opens the text area with the source and the cursor at its end"):
        b.click("Edit", "button('Edit', dialog())")
        editing(source)
        b.press(TAB)
        b.wait_equal("the rendered description", "bold", bold)
    with t.step("a click on a link in the rendered text does not start editing"):
        # The link would open a new tab; the app still gets the click.
        b.js("""void window.addEventListener('click', (ev) => {
            window.__link = ev.target.closest('a')?.href;
            if (window.__link) ev.preventDefault();
        }, true)""")
        b.click("the link", link)
        b.wait_equal("the click was on the link", f"{b.base}/healthz", "window.__link")
        b.settle()
        b.expect("the text area did not open", f"!{area} && !!{link}")
    with t.step("a click on the rendered text opens the text area"):
        b.click("the bold word", "dialog()?.querySelector('.description-rendered strong')")
        editing(source)
    with t.step("without a connection the text is saved on this device, and the page says that it waits"):
        t.replace_text("the description", "detail-description", "Now **stronger**")
        # Requests go to an address the browser refuses: a real failure of `fetch`.
        b.js("void (window.__fetch = window.fetch, window.fetch = () => window.__fetch('http://127.0.0.1:1/'))")
        b.press(TAB)
        b.wait_equal("the rendered description", "stronger", bold)
        t.saved()
        b.wait_equal("the notice", UNREACHABLE.format("1 change waits"), NOTICE)
    with t.step("once requests work again it is sent, and the notice goes"):
        b.js("void (window.fetch = window.__fetch)")
        b.synced()
        b.wait("no notice", f"!{NOTICE}")
        t.close_dialog()
        session = t.app.login(t.password)
        task = next(x["id"] for x in t.call("list_tasks", session, view="all")["active"] if x["title"] == "Described")
        if t.call("get_task_detail", session, task=task)["description"] != "Now **stronger**":
            raise CheckFailed("the server has another description")
        b.reload()
        t.open_task("Described")
        b.wait_equal("the same after a reload", "stronger", bold)


def tags(t):
    """Tag autocomplete by keyboard (TA001)."""
    b = t.b
    t.in_new_tag("zebra", "Has the tag")
    b.go()
    field = "document.getElementById('title')"
    with t.step("the list offers a new tag only when no tag matches"):
        b.type("the create field", field, "Use #zeq")
        b.wait_equal("the offer", ["Create new tag zeq"], "options('title-tag-list')")
        b.expect("the list is a listbox", "document.getElementById('title-tag-list').role === 'listbox'")
        b.press(BACKSPACE)
        b.wait_equal("the matching tag", ["zebra"], "options('title-tag-list')")
    with t.step("arrow and Enter take the tag, the next Enter creates the task with it"):
        b.press(DOWN)
        b.wait("the tag is marked for assistive technology",
               "text(document.getElementById(document.getElementById('title').getAttribute("
               "'aria-activedescendant'))) === 'zebra'")
        b.press(ENTER)
        b.wait_equal("the completed text", "Use #zebra", field + ".value.trim()")
        b.wait_equal("the list is closed", [], "options('title-tag-list')")
        b.expect("the task is not created yet", "!active('Use')")
        b.press(ENTER)
        b.wait_equal("the row has the tag", ["zebra"], "all('.task-tag', active('Use')).map(text)")
        b.reload()
        b.wait_equal("the same after a reload", ["zebra"], "all('.task-tag', active('Use')).map(text)")
    with t.step("in the dialog, Escape closes the list first and the dialog second"):
        t.open_task("Use")
        b.press(END)
        b.type("the title field", "document.getElementById('detail-title')", " #zeb")
        b.wait_equal("the list", ["zebra"], "options('detail-title-list')")
        b.press(ESCAPE)
        b.wait_equal("the list is closed", [], "options('detail-title-list')")
        b.expect("the dialog is still open", "!!dialog()")
        b.wait_equal("the chips", ["zebra"], "all('.chip', dialog()).map((chip) => text(chip.querySelector('span')))")
        t.close_dialog()
    with t.step("the + list of a task finds and creates tags, and says so"):
        t.open_task("Use")
        t.tag_picker("detail-tag", "zebra", creates=True)
        t.close_dialog()
    b.go()
    t.look_for_errors()
    with t.step("Enter right after typing a tag causes no error"):
        b.type("the create field", field, "Fast #zebra" + ENTER)
        b.wait("the new row", "active('Fast')")
        # The error comes 150 ms after the last key, if it comes.
        with contextlib.suppress(CheckFailed):
            b.wait("", "false", timeout=0.5)
        errors = b.page_errors()
        if errors:
            raise CheckFailed(errors[0])


def menu(t):
    """The context menu: delete, delay, pin (TK007, TK011, VL004) and its keys."""
    b = t.b
    t.in_new_tag("menus", "Keep me", "Remove me", "Delay me")
    with t.step("right-click, Delete removes the task and Undo brings it back"):
        b.right_click("the row", "titleOf(active('Keep me'))")
        b.choose("Delete")
        b.wait("the task is gone", "!active('Keep me')")
        b.click("Undo", "button('Undo')")
        b.wait("the task is back", "active('Keep me')")
        b.reload()
        b.wait("the same after a reload", "active('Keep me')")
    with t.step("a deleted task stays deleted after a reload"):
        b.right_click("the row", "titleOf(active('Remove me'))")
        b.choose("Delete")
        b.wait("the undo banner", "button('Undo')")
        b.reload()
        b.wait("the list", "active('Keep me')")
        b.expect("the task is gone", "!active('Remove me') && !done('Remove me')")
    with t.step("Delay to tomorrow moves the due date"):
        b.right_click("the row", "titleOf(active('Delay me'))")
        b.choose("Delay to tomorrow")
        b.wait("the banner", "all('.notice-banner').some((el) => text(el).startsWith('Delayed to '))")
        b.go("/?view=tomorrow")
        b.wait("the task is in Tomorrow", "active('Delay me')?.querySelector('.task-due')")
        b.expect("the other task is not", "!active('Keep me')")
    with t.step("Pin moves a tag to Pinned Views with the outline of a tag, Unpin back"):
        for item, heading in (("Pin", "Pinned Views"), ("Unpin", "Tags")):
            b.right_click("the tag in the pane", "paneTag('menus')")
            b.choose(item)
            b.wait_equal(f"the heading after {item}", heading, "paneTagHeading('menus')")
            b.reload()
            b.wait_equal("the same after a reload", heading, "paneTagHeading('menus')")
            b.wait_equal("the outline", [item == "Pin", "1px" if item == "Pin" else "0px"],
                         "((el) => [el.classList.contains('task-tag'), getComputedStyle(el).borderTopWidth])"
                         "(paneTag('menus').querySelector('span'))")
    with t.step("Shift+F10 opens the menu, arrows move in it, Escape returns the focus"):
        b.go()
        # A click on the title would open the dialog, so the focus starts on the
        # checkbox before it, and Tab moves on to the title.
        b.js("boxOf(active('Keep me')).focus()")
        b.press(TAB)
        b.expect("the title has focus", "document.activeElement === titleOf(active('Keep me'))")
        b.press(SHIFT, F10)
        at = "menuItems().indexOf(document.activeElement)"
        b.wait_equal("the first item has focus", 0, at)
        b.press(DOWN)
        b.wait_equal("arrow down", 1, at)
        b.press(UP)
        b.press(UP)
        b.wait("arrow up from the first goes to the last", f"{at} === menuItems().length - 1")
        b.press(ESCAPE)
        b.wait("the menu is closed", "!document.querySelector('.context-menu')")
        b.expect("the title has focus again", "document.activeElement === titleOf(active('Keep me'))")


def delay(t):
    """The "Delay to…" dialog and its banner (TK011)."""
    b = t.b
    t.in_new_tag("delaying", "Later")
    due = "text(active('Later')?.querySelector('.task-due'))"
    days = "all('.calendar-day', dialog()).map((el) => [el.ariaLabel, el.disabled])"

    def open_delay():
        b.right_click("the row", "titleOf(active('Later'))")
        b.choose("Delay to…")
        b.wait("the calendar", "dialog()?.querySelector('.calendar')")

    def days_are_right(month, after):
        """The calendar shows `month`; only its days later than `after` can be chosen."""
        count = ((month.replace(day=28) + datetime.timedelta(days=4)).replace(day=1) - month).days
        dates = [month + datetime.timedelta(days=n) for n in range(count)]
        b.wait_equal("the days, and whether each is disabled",
                     [[date.isoformat(), date <= after] for date in dates], days)

    def turn(label):
        b.click(label, "dialog().querySelector(`.calendar [aria-label=\"${a}\"]`)", label)

    def pick(date):
        """Picks a day; the banner and the row must have it, the row also after a reload."""
        shown = date.isoformat() if date.year != today.year else date.isoformat()[5:]
        b.click(f"the day {date}", "dialog().querySelector(`.calendar-day[aria-label=\"${a}\"]`)", date.isoformat())
        b.wait("the dialog is closed", "!dialog()")
        b.wait_equal("the banner", f"Delayed to {shown}.", "text(document.querySelector('.move-banner span'))")
        b.wait_equal("the due date in the row", shown, due)
        return shown

    with t.step("Delay to… for a task without a due date: only days after today can be chosen"):
        open_delay()
        today = datetime.date.fromisoformat(b.wait("today", "dialog().querySelector('.today')?.ariaLabel"))
        month = today.replace(day=1)
        following = (month + datetime.timedelta(days=32)).replace(day=1)
        days_are_right(month, today)
        turn("Previous month")
        days_are_right((month - datetime.timedelta(days=1)).replace(day=1), today)
        turn("Next month")
        turn("Next month")
        days_are_right(following, today)
    with t.step("a picked day moves the task and is in the banner, also after a reload"):
        shown = pick(following.replace(day=15))
        b.reload()
        b.wait_equal("the due date after a reload", shown, due)
    with t.step("the next time only days after the due date can be chosen, and tomorrow is not offered"):
        b.right_click("the row", "titleOf(active('Later'))")
        b.expect("Delay to tomorrow is not in the menu", "menuItem('Delay to…') && !menuItem('Delay to tomorrow')")
        b.press(ESCAPE)
        b.wait("the menu is closed", "!document.querySelector('.context-menu')")
        open_delay()
        days_are_right(following, following.replace(day=15))
    with t.step("the banner has no Undo, and its Open task opens the task"):
        pick(following.replace(day=16))
        b.wait_equal("the buttons", ["Open task"], "all('.move-banner button').map(text)")
        b.click("Open task", "button('Open task')")
        b.wait_equal("the dialog shows the task", "Later", "dialog() && value('detail-title')")
        b.wait("the banner is gone", "!document.querySelector('.move-banner')")
        t.close_dialog()
    with t.step("a completed task can't be delayed"):
        b.click("its checkbox", "boxOf(active('Later'))")
        b.right_click("the completed row", "titleOf(done('Later'))")
        b.expect("there is a menu without Delay",
                 "menuItem('Delete') && !menuItems().some((el) => text(el).startsWith('Delay'))")
        b.press(ESCAPE)


def views(t):
    """The create-view dialog (VL002)."""
    b = t.b
    t.in_new_tag("viewing", "Seen in the view")
    with t.step("the + list of a view only finds tags, and says so"):
        b.click("Create new View", "button('Create new View')")
        t.tag_picker("view-tag", "viewing", creates=False)
        t.close_dialog()
    with t.step("the create-view dialog creates a view and opens it"):
        b.click("Create new View", "button('Create new View')")
        b.type("the name", "document.getElementById('view-name')", "My view")
        b.click("the + button", "dialog().querySelector('.tag-add')")
        b.type("the tag field", "document.getElementById('view-tag-input')", "viewi")
        b.wait_equal("the tags to choose", ["viewing"], "options('view-tag-list')")
        b.press(DOWN)
        b.press(ENTER)
        b.wait_equal("the chosen tag", 1, "all('.chip', dialog()).length")
        b.click("Create", "button('Create', dialog())")
        b.wait_path("/[?]view=custom:[0-9a-f-]{36}")
        b.wait("the dialog is closed", "!dialog()")
    with t.step("the view is in the pane and shows only matching tasks, also after a reload"):
        for _ in range(2):
            b.wait_equal("the current entry", "page", "paneLink('My view')?.getAttribute('aria-current')")
            b.wait_equal("its tasks", ["Seen in the view"], "names(activeRows())")
            b.reload()


# What the dialog of a custom view shows, in the order of VIEW_EMPTY below.
VIEW_FIELDS = """dialog() && [
    text(dialog().querySelector('h2')),
    document.getElementById('view-name').value,
    all('.chip', dialog()).map((chip) => text(chip.querySelector('span'))),
    ...['view_start_from', 'view_start_to', 'view_due_from', 'view_due_to', 'window_basis', 'window_days']
        .map((name) => dialog().querySelector(`[name=${name}]`).value),
    dialog().querySelector('[name=match_mode]:checked')?.value,
]"""
VIEW_EMPTY = ["Create new View", "", [], "", "", "", "", "", "", "all"]


def edit_view(t):
    """Editing a custom view (VL005)."""
    b = t.b
    t.in_new_tag("vone", "Task one")
    t.in_new_tag("vtwo", "Task two")
    other = t.app.login(t.password)
    one, two = t.tag_handle("vone"), t.tag_handle("vtwo")
    stored = {"start_from": "2031-01-02", "start_to": "2031-01-03", "due_from": "2031-02-04",
              "due_to": "2031-02-05", "window_basis": "start", "window_days": "30"}
    view = t.add_view(other, "Before", one, **stored)
    t.add_view(other, "Taken", two)
    t.add_event(other, "Some event", one)
    path = f"/?view=custom:{view}"
    b.go(path)
    b.wait_equal("the tasks of the view", ["Task one"], "names(activeRows())")

    def open_edit(name):
        b.right_click(f"the view {name} in the pane", "paneLink(a)", name)
        b.choose("Edit")
        b.wait("the dialog has loaded", "button('Save', dialog()) && !button('Save', dialog()).disabled")

    with t.step("Edit is in the menu of custom views and events only"):
        targets = {"view": "paneLink('Before')", "event": "paneEvent('Some event')",
                   "tag": "paneTag('vone')", "task": "titleOf(active('Task one'))"}
        for kind, target in targets.items():
            b.right_click(f"the {kind}", target)
            if b.js("!!menuItem('Edit')") != (kind in ("view", "event")):
                raise CheckFailed(f"the menu of a {kind}: {b.js('menuItems().map(text)')}")
            b.press(ESCAPE)
            b.wait("the menu is closed", "!document.querySelector('.context-menu')")
    with t.step("Edit opens the dialog with everything that is stored"):
        open_edit("Before")
        b.wait_equal("the fields", ["Edit View", "Before", ["vone"], *stored.values(), "any"], VIEW_FIELDS)
    with t.step("Save changes name and conditions; pane and list follow, also after a reload"):
        t.replace_text("the name", "view-name", "After")
        t.replace_text("the days", "view-window-days", "45")
        b.click("the x of the tag", "dialog().querySelector('.chip-remove')")
        b.click("the + button", "dialog().querySelector('.tag-add')")
        b.type("the tag field", "document.getElementById('view-tag-input')", "vtw")
        b.wait_equal("the tags to choose", ["vtwo"], "options('view-tag-list')")
        b.press(DOWN)
        b.press(ENTER)
        b.wait_equal("the chosen tag", ["vtwo"], f"({VIEW_FIELDS})[2]")
        b.click("Save", "button('Save', dialog())")
        b.wait("the dialog is closed", "!dialog()")
        for _ in range(2):
            b.wait_equal("the tasks of the view", ["Task two"], "names(activeRows())")
            b.wait("the new name is the current entry", "paneLink('After')?.ariaCurrent === 'page'")
            b.expect("the old name is gone", "!paneLink('Before')")
            b.expect("the address is the same", "location.pathname + location.search === a", path)
            b.reload()
    changed = ["Edit View", "After", ["vtwo"], *(stored | {"window_days": "45"}).values(), "any"]
    with t.step("a taken name shows the error and keeps the input"):
        open_edit("After")
        b.wait_equal("the fields", changed, VIEW_FIELDS)
        t.replace_text("the name", "view-name", "taken")
        b.click("Save", "button('Save', dialog())")
        b.wait_equal("the error", "You already have a view or event with that name. "
                     "Old events that are hidden are listed in the settings.",
                     "text(all('.error-banner', dialog()).find(seen))")
        b.wait_equal("the fields", ["Edit View", "taken", *changed[2:]], VIEW_FIELDS)
        t.close_dialog()
        b.reload()
        b.wait("both names are unchanged", "paneLink('After') && paneLink('Taken') && !paneLink('taken')")
    with t.step("Create new View is empty after an edit"):
        open_edit("After")
        t.close_dialog()
        b.click("Create new View", "button('Create new View')")
        b.wait_equal("the fields", VIEW_EMPTY, VIEW_FIELDS)
        b.expect("there is no error", "!all('.error-banner', dialog()).some(seen)")
        t.close_dialog()


# What the event dialog shows: heading, name, tags, dates, the ticked tasks, whether
# the Template select is there, and the button.
EVENT_FIELDS = """dialog() && [
    text(dialog().querySelector('h2')),
    document.getElementById('event-name').value,
    all('.chip', dialog()).map((chip) => text(chip.querySelector('span'))),
    ...['event_start', 'event_end'].map((name) => dialog().querySelector(`[name=${name}]`).value),
    all('.event-pauses label', dialog()).filter((el) => el.querySelector('input').checked)
        .map((el) => text(el.querySelector('span'))),
    seen(document.getElementById('event-template')),
    text(dialog().querySelector('[type=submit]')),
]"""
EVENT_EMPTY = ["Create new Event", "", [], "", "", [], True, "Create"]


def event(t):
    """Creating and editing an event, and its paused task moving out and back (EV001, EV003)."""
    b = t.b
    t.in_new_tag("away", "Not repeating")
    tag_view = b.js("location.search")
    due = "text(active('Take out the trash')?.querySelector('.task-due'))"

    pick = t.pick_date

    def tick():
        b.click("the paused task", "all('.event-pauses label', dialog())"
                ".find((el) => text(el).startsWith('Take out the trash')).querySelector('input')")

    def open_edit(name):
        b.right_click(f"the event {name} in the pane", "paneEvent(a)", name)
        b.choose("Edit")
        b.wait("the dialog has loaded", "button('Save', dialog()) && !button('Save', dialog()).disabled")

    def save():
        b.click("Save", "button('Save', dialog())")
        b.wait("the dialog is closed", "!dialog()")

    def due_is(date, what):
        """The date in the row now, and after a reload."""
        for _ in range(2):
            b.wait_equal(what, date, due)
            b.reload()

    b.type("the create field", "document.getElementById('title')", "Take out the trash")
    b.click("the calendar button", "document.getElementById('date-popover-button')")
    b.click("the due date field", "document.getElementById('due_date_button')")
    today = datetime.date.fromisoformat(
        b.wait("today in the calendar", "document.querySelector('.calendar-day.today')?.ariaLabel"))
    b.click("today", "document.querySelector('.calendar-day.today')")
    b.wait("the calendar is closed", "!document.querySelector('.calendar')")
    b.click("Weekly", "all('option', document.getElementById('due_date_repeat_kind')).find((el) => text(el) === 'Weekly')")
    b.type("the create field", "document.getElementById('title')", ENTER)
    old = b.wait("the due date of the new row", due)
    end, week = today + datetime.timedelta(days=2), today + datetime.timedelta(days=7)
    moved = week.isoformat() if week.year != today.year else week.isoformat()[5:]
    stored = ["Edit Event", "Trip", ["away"], today.isoformat(), end.isoformat(),
              ["Take out the trash"], False, "Save"]

    with t.step("the + list of an event only finds tags, and says so"):
        b.click("Create new Event", "button('Create new Event')")
        t.tag_picker("event-tag", "away", creates=False)
        t.close_dialog()
    with t.step("creating an event moves the paused task to its first date after it"):
        b.click("Create new Event", "button('Create new Event')")
        b.wait_equal("the fields", EVENT_EMPTY, EVENT_FIELDS)
        b.type("the name", "document.getElementById('event-name')", "Trip")
        pick("event_start", today)
        pick("event_end", end)
        b.click("the + button", "dialog().querySelector('.tag-add')")
        b.type("the tag field", "document.getElementById('event-tag-input')", "awa")
        b.wait_equal("the tags to choose", ["away"], "options('event-tag-list')")
        b.press(DOWN)
        b.press(ENTER)
        b.wait_equal("the chosen tag", 1, "all('.chip', dialog()).length")
        tick()
        b.click("Create", "button('Create', dialog())")
        b.wait_path("/[?]view=event:[0-9a-f-]{36}")
        b.go("/" + tag_view)
        due_is(moved, "the moved due date")
    with t.step("Edit opens the dialog with everything that is stored and no Template"):
        open_edit("Trip")
        b.wait_equal("the fields", stored, EVENT_FIELDS)
    with t.step("an event that starts later lets the task go back to its old date"):
        t.replace_text("the name", "event-name", "Short trip")
        pick("event_start", today + datetime.timedelta(days=1))
        save()
        b.wait("the new name is in the pane", "paneEvent('Short trip') && !paneEvent('Trip')")
        b.expect("the address is the same", "location.search === a", tag_view)
        due_is(old, "the old due date")
    stored[1], stored[3] = "Short trip", (today + datetime.timedelta(days=1)).isoformat()
    with t.step("a wrong date shows the error and keeps the input; nothing is saved"):
        open_edit("Short trip")
        pick("event_start", today + datetime.timedelta(days=3))
        b.click("Save", "button('Save', dialog())")
        b.wait("the error", "all('.error-banner', dialog()).some((el) => seen(el) && text(el))")
        wrong = [*stored[:3], (today + datetime.timedelta(days=3)).isoformat(), *stored[4:]]
        b.wait_equal("the fields", wrong, EVENT_FIELDS)
        t.close_dialog()
        open_edit("Short trip")
        b.wait_equal("the stored fields", stored, EVENT_FIELDS)
        b.expect("there is no error", "!all('.error-banner', dialog()).some(seen)")
    with t.step("starting today again it moves the task out, without the pause the task is back"):
        pick("event_start", today)
        save()
        due_is(moved, "the moved due date")
        open_edit("Short trip")
        tick()
        save()
        due_is(old, "the old due date")
    stored[3] = today.isoformat()
    with t.step("Create new Event is empty after an edit, with the Template select"):
        open_edit("Short trip")
        b.wait_equal("the fields", [*stored[:5], [], *stored[6:]], EVENT_FIELDS)
        t.close_dialog()
        b.click("Create new Event", "button('Create new Event')")
        b.wait_equal("the fields", EVENT_EMPTY, EVENT_FIELDS)
        b.expect("there is no error", "!all('.error-banner', dialog()).some(seen)")
        t.close_dialog()
    with t.step("a chosen template does not get into an edit, nor the edit into a new event"):
        b.right_click("the event in the pane", "paneEvent('Short trip')")
        b.choose("Save as template")
        b.wait("the banner", "text(document.querySelector('.template-banner')).startsWith('Saved as template')")
        b.click("Create new Event", "button('Create new Event')")
        b.click("the template", "all('option', document.getElementById('event-template')).find((el) => text(el) === 'Short trip')")
        b.wait_equal("the name of the template", "Short trip", "value('event-name')")
        t.replace_text("the name", "event-name", "Another")
        t.close_dialog()
        open_edit("Short trip")
        tick()
        b.wait_equal("the fields", stored, EVENT_FIELDS)
        save()
        due_is(moved, "the moved due date")
        b.click("Create new Event", "button('Create new Event')")
        b.wait_equal("the fields", EVENT_EMPTY, EVENT_FIELDS)
        # The templates load after the dialog opened; nothing may be filled in then.
        b.wait("the templates", "all('option', document.getElementById('event-template')).length === 2")
        b.expect("the fields are still empty", f"JSON.stringify({EVENT_FIELDS}) === JSON.stringify(a)", EVENT_EMPTY)
        t.close_dialog()
    with t.step("deleting the event lets its moved task go back"):
        b.right_click("the event in the pane", "paneEvent('Short trip')")
        b.choose("Delete")
        b.click("Delete", "button('Delete', dialog())")
        b.wait("the event is gone", "!dialog() && !paneEvent('Short trip')")
        due_is(old, "the old due date")


def any_length(t):
    """An event template without a length, and the end date it leaves open (EV002)."""
    b = t.b
    t.in_new_tag("business", "Not in an event")
    today = datetime.date.fromisoformat(b.js("new Date().toLocaleDateString('sv')"))
    day = lambda n: today + datetime.timedelta(days=n)
    text_of = lambda date: date.isoformat() if date else ""
    dates = "['event_start', 'event_end'].map((name) => dialog().querySelector(`[name=${name}]`).value)"
    item = "text(all('.template-item').find((el) => text(el).startsWith(a)))"

    def open_templates():
        b.command("WebDriver:Navigate", {"url": b.base + "/templates"})
        b.wait("the code of the page runs", "codeRuns()")

    def template(name):
        b.click(f"the template {name}", "all('option', document.getElementById('event-template')).find((el) => text(el) === a)", name)
        b.wait_equal("the name", "" if name == "None" else name, "value('event-name')")

    def dates_are(start, end):
        b.settle()
        b.wait_equal("the dates", [text_of(start), text_of(end)], dates)

    def new_event():
        """The dialog with nothing left from before."""
        b.reload()
        b.click("Create new Event", "button('Create new Event')")
        b.wait("the templates", "all('option', document.getElementById('event-template')).length >= 3")

    other = t.app.login(t.password)
    t.call("save_event_template", other, id="", name="Fixed trip", length_days="3",
               tags=t.tag_handle("business"), pauses="", tasks="")
    b.synced()  # see the known bugs of `devices`: a page may have read its list before
    with t.step("the + list of an event template only finds tags, and says so"):
        open_templates()
        b.click("the button for a new event template",
                "document.getElementById('event-templates-heading').parentElement.querySelector(':scope > button')")
        t.tag_picker("event-template-tag", "business", creates=False)
        t.close_dialog()
    with t.step("a template is saved with an empty length, which its hint allows, and reads Any length"):
        open_templates()
        b.click("the button for a new event template",
                "document.getElementById('event-templates-heading').parentElement.querySelector(':scope > button')")
        t.replace_text("the name", "event-template-name", "Open trip")
        b.wait_equal("the hint of the length", "Leave empty if it differs from time to time.",
                     "text(document.getElementById(document.getElementById('event-template-length').getAttribute('aria-describedby')))")
        b.click("the + button", "dialog().querySelector('.tag-add')")
        b.type("the tag field", "document.getElementById('event-template-tag-input')", "busin")
        b.wait_equal("the tags to choose", ["business"], "options('event-template-tag-list')")
        b.press(DOWN)
        b.press(ENTER)
        b.wait_equal("the chosen tag", 1, "all('.chip', dialog()).length")
        b.click("Save", "button('Save', dialog())")
        b.wait("the dialog is closed", "!dialog()")
        b.wait("Any length in the list", f"{item}?.includes('Any length')", "Open trip")
        b.expect("the other one has its days", f"{item}.includes('3 days')", "Fixed trip")
    with t.step("Edit gives it a length and takes it away again"):
        for length, shown in (("5", "5 days"), ("", "Any length")):
            b.click("Edit", "button('Edit', all('.template-item').find((el) => text(el).startsWith('Open trip')))")
            b.wait_equal("the name", "Open trip", "value('event-template-name')")
            if length:
                b.expect("the length is empty", "value('event-template-length') === ''")
                t.replace_text("the length", "event-template-length", length)
            else:
                b.expect("the length is there", "value('event-template-length') === '5'")
                t.replace_text("the length", "event-template-length", BACKSPACE)
            b.click("Save", "button('Save', dialog())")
            b.wait("the dialog is closed", "!dialog()")
            b.wait(f"{shown} in the list", f"{item}?.includes('{shown}')", "Open trip")
    handle = next(e["id"] for e in t.call("list_templates", other)["events"] if e["name"] == "Open trip")
    t.call("save_event_template", other, id=handle, name="Open trip", length_days="", pauses="",
               tags=t.tag_handle("business"),
               tasks="1\tPack\nduring\t1\tMeet\nduring\t200\tReport\nafter\t0\tUnpack")
    b.synced()  # see the known bugs of `devices`: a page may have read its list before
    with t.step("an end date chosen by hand stays when the template without a length is chosen first"):
        new_event()
        t.pick_date("event_start", today)
        t.pick_date("event_end", day(5))
        template("Open trip")
        dates_are(today, day(5))
        t.pick_date("event_start", day(1))
        dates_are(day(1), day(5))
    with t.step("a template with a length fills in the end date, the one without clears it"):
        new_event()
        t.pick_date("event_start", today)
        template("Fixed trip")
        dates_are(today, day(2))
        template("Open trip")
        dates_are(today, None)
        template("Fixed trip")
        dates_are(today, day(2))
    with t.step("an end date chosen by hand after a template with a length stays too"):
        new_event()
        template("Fixed trip")
        t.pick_date("event_start", today)
        t.pick_date("event_end", day(5))
        template("Open trip")
        dates_are(today, day(5))
    with t.step("an end date from a length is cleared with None in between as well"):
        new_event()
        t.pick_date("event_start", today)
        template("Fixed trip")
        template("None")
        template("Open trip")
        dates_are(today, None)
    with t.step("Use leaves the end date empty when the start is picked, and it is required"):
        open_templates()
        b.click("Use", "button('Use', all('.template-item').find((el) => text(el).startsWith('Open trip')))")
        b.wait_equal("the name", "Open trip", "value('event-name')")
        t.pick_date("event_start", today)
        dates_are(today, None)
        b.click("Create", "button('Create', dialog())")
        b.wait("the error", "all('.error-banner', dialog()).some((el) => seen(el) && text(el))")
        dates_are(today, None)
    with t.step("the event gets its tasks, During after the end due on the last day"):
        t.pick_date("event_end", day(3))
        b.click("Create", "button('Create', dialog())")
        b.wait_path("/[?]view=event:[0-9a-f-]{36}")
        want = {"Pack": day(-1), "Meet": day(1), "Report": day(3), "Unpack": day(4)}
        for title, date in want.items():
            b.wait(f"the task {title}", "active(a)", title)
            t.open_task(title)
            b.wait_equal(f"the due date of {title}", date.isoformat(), "dialog().querySelector('[name=detail_due]').value")
            t.close_dialog()


# The open template dialogs, found by their label (the choice dialog opens on top).
TASK_TEMPLATE = "document.querySelector('dialog[open][aria-label=\"Task template\"]')"
EVENT_TEMPLATE = "document.querySelector('dialog[open][aria-label=\"Event template\"]')"
CHOOSE_TASKS = "document.querySelector('dialog[open][aria-label=\"Choose tasks\"]')"


def labelled(root, label):
    """The element with this aria-label in `root` (a JavaScript expression)."""
    return f"{root}?.querySelector('[aria-label=\"{label}\"]')"


def template_subtasks(t):
    """Subtasks in task and event templates (TK015)."""
    b = t.b
    t.in_new_tag("camping", "Tent")
    b.go()
    t.add_task("Pack bag #gear")
    other = t.app.login(t.password)
    tag = t.tag_handle("camping")
    pack = next(x["id"] for x in t.call("list_tasks", other, view="all")["active"] if x["title"] == "Pack bag")
    for title in ("Socks", "Stove"):
        t.call("create_subtask", other, parent=pack, title=title)
    item = "all('.template-item').find((el) => text(el).startsWith(a))"

    def fields(root):
        """The text fields of the lines of a dialog: [label, value]."""
        return f"all('.template-line input[type=text]', {root}).map((el) => [el.getAttribute('aria-label'), el.value])"

    def open_templates():
        b.command("WebDriver:Navigate", {"url": b.base + "/templates"})
        b.wait("the code of the page runs", "codeRuns()")

    def new_template(heading):
        b.click(f"the button for a new {heading}",
                f"document.getElementById('{heading.replace(' ', '-')}s-heading').parentElement.querySelector(':scope > button')")

    def type_in(root, label, value):
        b.type(label, labelled(root, label), value)

    with t.step("the task template dialog adds and removes subtasks, and an empty one is left out at Save"):
        open_templates()
        new_template("task template")
        b.type("the text", "document.getElementById('template-text')", "Clean house")
        b.expect("no subtask yet", f"!seen({TASK_TEMPLATE}.querySelector('.template-line-list'))")
        for _ in range(3):
            b.click("Add subtask", f"button('Add subtask', {TASK_TEMPLATE})")
        for n, value in ((1, "Kitchen"), (2, "Bath"), (3, "Attic")):
            type_in(TASK_TEMPLATE, f"Subtask {n}", value)
        b.click("× of subtask 2", labelled(TASK_TEMPLATE, "Remove subtask 2"))
        b.wait_equal("the subtasks are numbered again", [["Subtask 1", "Kitchen"], ["Subtask 2", "Attic"]],
                     fields(TASK_TEMPLATE))
        b.click("Add subtask", f"button('Add subtask', {TASK_TEMPLATE})")
        b.click("Save", f"button('Save', {TASK_TEMPLATE})")
        b.wait("the dialog is closed", "!dialog()")
        b.wait_equal("the list says how many", True, f"text({item}).includes('2 subtasks')", "Clean house")
        saved = next(x for x in t.call("list_templates", other)["tasks"] if x["text"] == "Clean house")
        if saved["subtasks"] != ["Kitchen", "Attic"]:
            raise CheckFailed(f"stored subtasks: {saved['subtasks']!r}")
    with t.step("after a reload Edit shows the subtasks, and a change is saved"):
        b.reload()
        b.wait("the code of the page runs", "codeRuns()")
        b.click("Edit", f"button('Edit', {item})", "Clean house")
        b.wait_equal("the subtasks", [["Subtask 1", "Kitchen"], ["Subtask 2", "Attic"]],
                     fields(TASK_TEMPLATE))
        type_in(TASK_TEMPLATE, "Subtask 2", " #dust")
        b.click("Save", f"button('Save', {TASK_TEMPLATE})")
        b.wait("the dialog is closed", "!dialog()")
        b.reload()
        b.wait("the code of the page runs", "codeRuns()")
        b.click("Edit", f"button('Edit', {item})", "Clean house")
        b.wait_equal("the changed subtask", [["Subtask 1", "Kitchen"], ["Subtask 2", "Attic #dust"]],
                     fields(TASK_TEMPLATE))
        b.click("Cancel", f"button('Cancel', {TASK_TEMPLATE})")
        b.wait("the dialog is closed", "!dialog()")
    with t.step("a template's tag is shown without # in the list and in the menu of the create form, its field keeps it"):
        t.call("save_task_template", other, id="", text="Air <b>it</b> #gear", description="",
                   due_offset="", start_offset="")
        b.synced()  # see the known bugs of `devices`: a page may have read its list before
        b.reload()
        b.wait("the code of the page runs", "codeRuns()")
        shown = "[text(a), all('.task-tag', a).map(text)]"
        b.wait_equal("the template", ["Air <b>it</b> gear", ["gear"]],
                     f"((a) => {shown})({item}?.querySelector('.template-text'))", "Air")
        b.click("Edit", f"button('Edit', {item})", "Air")
        b.wait_equal("the text as typed", "Air <b>it</b> #gear", "value('template-text')")
        b.click("Cancel", f"button('Cancel', {TASK_TEMPLATE})")
        b.wait("the dialog is closed", "!dialog()")
        b.click("Delete", f"button('Delete', {item})", "Air")
        b.wait_equal("the question has only the title", "Delete template Air <b>it</b>?", "text(dialog()?.querySelector('h2'))")
        b.click("Cancel", "button('Cancel', dialog())")
        b.wait("the dialog is closed", "!dialog()")
        b.go()
        b.click("the templates button", "document.getElementById('template-button')")
        entry = "menuItems().find((el) => text(el).startsWith('Air'))"
        b.wait_equal("the menu entry", ["Air <b>it</b> gear", ["gear"]],
                     f"((a) => a && {shown})({entry})")
        b.click("the menu entry", entry)
        b.wait_equal("the tag of the new task", ["gear"], "active(a) ? all('.task-tag', active(a)).map(text) : null",
                     "Air <b>it</b>")
        open_templates()
    with t.step("Create task makes the task with its subtasks under it, in order"):
        b.click("Create task", f"button('Create task', {item})", "Clean house")
        b.wait_path("/[?]view=all&notice=from_template")
        b.hydrated()
        b.wait_equal("the subtasks are under the task", ["Clean house", "Clean house"],
                     "['Kitchen', 'Attic'].map(parentName)")
        b.expect("in order", "names(activeRows()).indexOf('Kitchen') < names(activeRows()).indexOf('Attic')")
    with t.step("Add subtask on an event template line puts it under that line, after its subtasks"):
        open_templates()
        new_template("event template")
        t.replace_text("the name", "event-template-name", "Camping trip")
        t.replace_text("the length", "event-template-length", "3")
        b.click("the + button", f"{EVENT_TEMPLATE}.querySelector('.tag-add')")
        b.type("the tag field", "document.getElementById('event-template-tag-input')", "campi")
        b.wait_equal("the tags to choose", ["camping"], "options('event-template-tag-list')")
        b.press(DOWN)
        b.press(ENTER)
        b.wait_equal("the chosen tag", 1, f"all('.chip', {EVENT_TEMPLATE}).length")
        b.click("Add task", f"button('Add task', {EVENT_TEMPLATE})")
        type_in(EVENT_TEMPLATE, "Task 1", "Book site")
        b.click("Add task", f"button('Add task', {EVENT_TEMPLATE})")
        type_in(EVENT_TEMPLATE, "Task 2", "Drive")
        b.click("Add subtask to task 1", labelled(EVENT_TEMPLATE, "Add subtask to task 1"))
        type_in(EVENT_TEMPLATE, "Task 1: subtask 1", "Call ranger")
        b.click("Add subtask to task 1", labelled(EVENT_TEMPLATE, "Add subtask to task 1"))
        type_in(EVENT_TEMPLATE, "Task 1: subtask 2", "Pay fee")
        b.wait_equal("the lines", [["Task 1", "Book site"], ["Task 1: subtask 1", "Call ranger"],
                                   ["Task 1: subtask 2", "Pay fee"], ["Task 2", "Drive"]],
                     fields(EVENT_TEMPLATE))
        b.expect("a subtask line has no phase and no days",
                 f"!{EVENT_TEMPLATE}.querySelector('.template-subline select, .template-subline input[type=number]')")
    with t.step("removing a task line removes its subtasks"):
        b.click("Add subtask to task 2", labelled(EVENT_TEMPLATE, "Add subtask to task 2"))
        type_in(EVENT_TEMPLATE, "Task 2: subtask 1", "Fuel")
        b.click("× of task 2", labelled(EVENT_TEMPLATE, "Remove task 2"))
        b.wait_equal("the lines", [["Task 1", "Book site"], ["Task 1: subtask 1", "Call ranger"],
                                   ["Task 1: subtask 2", "Pay fee"]],
                     fields(EVENT_TEMPLATE))
        b.click("× of a subtask", labelled(EVENT_TEMPLATE, "Remove subtask 1 of task 1"))
        b.wait_equal("the subtask is gone, the next one renumbered",
                     [["Task 1", "Book site"], ["Task 1: subtask 1", "Pay fee"]],
                     fields(EVENT_TEMPLATE))
        b.click("Add subtask to task 1", labelled(EVENT_TEMPLATE, "Add subtask to task 1"))
        type_in(EVENT_TEMPLATE, "Task 1: subtask 2", "Call ranger")
    with t.step("Choose tasks brings the subtasks of a chosen task along"):
        b.click("Add task", f"button('Add task', {EVENT_TEMPLATE})")
        b.click("Add subtask to task 2", labelled(EVENT_TEMPLATE, "Add subtask to task 2"))
        type_in(EVENT_TEMPLATE, "Task 2: subtask 1", "Lost with its empty task")
        b.click("Choose tasks", f"button('Choose tasks', {EVENT_TEMPLATE})")
        choice = f"all('label', {CHOOSE_TASKS}).find((el) => text(el).startsWith(a))"
        b.wait_equal("the task shows its subtasks", "Pack bag gear · 2 subtasks", f"text({choice})", "Pack bag")
        b.click("the task", f"{choice}.querySelector('input')", "Pack bag")
        b.click("Add 1", f"button('Add 1', {CHOOSE_TASKS})")
        b.wait("the choice is closed", f"!{CHOOSE_TASKS}")
        b.wait_equal("the lines", [["Task 1", "Book site"], ["Task 1: subtask 1", "Pay fee"],
                                   ["Task 1: subtask 2", "Call ranger"],
                                   ["Task 2", ""], ["Task 2: subtask 1", "Lost with its empty task"],
                                   ["Task 3", "Pack bag #gear"], ["Task 3: subtask 1", "Socks"],
                                   ["Task 3: subtask 2", "Stove"]],
                     fields(EVENT_TEMPLATE))
    with t.step("Save leaves out the empty task line with its subtasks, and the list counts the tasks only"):
        b.click("Save", f"button('Save', {EVENT_TEMPLATE})")
        b.wait("the dialog is closed", "!dialog()")
        b.wait_equal("the summary", True, f"text({item}).includes('3 days · 2 tasks')", "Camping trip")
        saved = next(x for x in t.call("list_templates", other)["events"] if x["name"] == "Camping trip")
        lines = [[x["text"], x["subtask"]] for x in saved["tasks"]]
        want = [["Book site", False], ["Pay fee", True], ["Call ranger", True],
                ["Pack bag #gear", False], ["Socks", True], ["Stove", True]]
        if lines != want:
            raise CheckFailed(f"stored lines: {lines!r}")
        b.reload()
        b.wait("the code of the page runs", "codeRuns()")
        b.click("Edit", f"button('Edit', {item})", "Camping trip")
        b.wait_equal("the lines after a reload", [["Task 1", "Book site"], ["Task 1: subtask 1", "Pay fee"],
                                                  ["Task 1: subtask 2", "Call ranger"], ["Task 2", "Pack bag #gear"],
                                                  ["Task 2: subtask 1", "Socks"], ["Task 2: subtask 2", "Stove"]],
                     fields(EVENT_TEMPLATE))
        b.click("Cancel", f"button('Cancel', {EVENT_TEMPLATE})")
        b.wait("the dialog is closed", "!dialog()")
    full = "\n".join(["before\t\tFull"] + ["sub\t\tline"] * 47)
    t.call("save_event_template", other, id="", name="Almost full", length_days="3", tags=tag, pauses="",
               tasks=full)
    b.synced()  # see the known bugs of `devices`: a page may have read its list before
    with t.step("Choose tasks counts the subtasks against the room left"):
        b.reload()
        b.wait("the code of the page runs", "codeRuns()")
        b.click("Edit", f"button('Edit', {item})", "Almost full")
        b.wait_equal("48 lines", 48, f"all('.template-line', {EVENT_TEMPLATE}).length")
        b.click("Choose tasks", f"button('Choose tasks', {EVENT_TEMPLATE})")
        choice = f"all('label', {CHOOSE_TASKS}).find((el) => text(el).startsWith(a))"
        b.click("the task with two subtasks", f"{choice}.querySelector('input')", "Pack bag")
        b.wait_equal("no room for three lines", "There is room for 2 more lines. Each subtask takes a line too.", f"text({CHOOSE_TASKS}.querySelector('[role=status]'))")
        b.expect("Add is off", f"button('Add 1', {CHOOSE_TASKS}).disabled")
        b.click("the task again", f"{choice}.querySelector('input')", "Pack bag")
        b.click("a task without subtasks", f"{choice}.querySelector('input')", "Tent")
        b.wait("Add is on", f"!button('Add 1', {CHOOSE_TASKS}).disabled")
        b.click("Add 1", f"button('Add 1', {CHOOSE_TASKS})")
        b.wait_equal("49 lines", 49, f"all('.template-line', {EVENT_TEMPLATE}).length")
        b.click("Add subtask to task 2", labelled(EVENT_TEMPLATE, "Add subtask to task 2"))
        b.wait_equal("50 lines", 50, f"all('.template-line', {EVENT_TEMPLATE}).length")
        b.expect("no room for more", f"button('Add task', {EVENT_TEMPLATE}).disabled"
                 f" && {labelled(EVENT_TEMPLATE, 'Add subtask to task 1')}.disabled")
        b.click("Cancel", f"button('Cancel', {EVENT_TEMPLATE})")
        b.wait("the dialog is closed", "!dialog()")
    with t.step("the create-event dialog shows the subtask lines indented"):
        b.click("Use", f"button('Use', {item})", "Camping trip")
        b.wait_equal("the name", "Camping trip", "value('event-name')")
        # The line without when a task is due (muted). Its `#` is checked in the next step.
        shown = ("all('.template-lines li', dialog()).map((li) => { const line = li.cloneNode(true);"
                 " line.querySelector('.muted')?.remove();"
                 " return [text(line).replace('#', ''), li.classList.contains('template-subline')]; })")
        b.wait_equal("the lines", [["Book site", False], ["Pay fee", True], ["Call ranger", True],
                                   ["Pack bag gear", False], ["Socks", True], ["Stove", True]], shown)
        b.expect("a subtask line is indented",
                 "parseFloat(getComputedStyle(dialog().querySelector('.template-subline')).marginLeft) > "
                 "parseFloat(getComputedStyle(dialog().querySelector('.template-lines li')).marginLeft)")
    with t.step("the create-event dialog shows the tags of a template line without #"):
        b.expect("no line has a #", "!text(dialog().querySelector('.template-lines')).includes('#')")
    with t.step("the event of the template gets the subtasks"):
        today = datetime.date.fromisoformat(b.js("new Date().toLocaleDateString('sv')"))
        t.pick_date("event_start", today)
        b.click("Create", "button('Create', dialog())")
        b.wait_path("/[?]view=event:[0-9a-f-]{36}")
        b.wait_equal("the subtasks are under their tasks", ["Book site", "Book site", "Pack bag", "Pack bag"],
                     "['Pay fee', 'Call ranger', 'Socks', 'Stove'].map(parentName)")
        b.expect("in order", "names(activeRows()).indexOf('Pay fee') < names(activeRows()).indexOf('Call ranger')")


def old_events(t):
    """The hidden old events in the settings, and removing them (EV004, EV005)."""
    b = t.b
    t.in_new_tag("gone", "Souvenirs")
    other = t.app.login(t.password)
    tag = t.tag_handle("gone")
    # 50 wide characters without a space: the longest name there is.
    long = "W" * 50
    trip = t.add_event(other, "Old trip", tag, "2020-05-01", "2020-05-04")
    t.add_event(other, long, tag, "2020-06-01", "2020-06-04")
    section = "document.getElementById('old-events-heading').parentElement"
    listed = f"all('.old-events li', {section}).map(text)"
    both = ["Old trip 2020-05-01 – 2020-05-04", f"{long} 2020-06-01 – 2020-06-04"]
    none = f"text({section}).includes('No old events are hidden.')"
    fits = "document.documentElement.scrollWidth <= innerWidth"

    with t.step("an old event with an open task is in the pane, not in the settings"):
        b.go("/settings")
        b.wait("the text", none)
        b.expect("there is no button", "!button('Remove hidden events')")
        b.expect("the event is in the pane", "paneEvent('Old trip')")
    with t.step("with its task done it is in the settings, not in the pane; its link opens it"):
        b.go(f"/?view=event:{trip}")
        b.click("the checkbox", "boxOf(active('Souvenirs'))")
        b.wait("the task is done", "done('Souvenirs')")
        b.expect("the open event stays in the pane", "paneEvent('Old trip')")
        b.go("/settings")
        b.wait_equal("the listed events", both, listed)
        b.wait("neither is in the pane", "paneLink('All') && !paneEvent('Old trip') && !paneEvent('WWW')")
        b.click("the link", "button('Old trip')")
        b.wait_path(f"/[?]view=event:{trip}")
        b.wait("the event", "all('h2').some((el) => text(el) === 'Old trip') && done('Souvenirs')")
        b.wait("it is in the pane", "paneEvent('Old trip') && !paneEvent('WWW')")
    with t.step("a long name does not make the page or the dialog wider than a narrow window"):
        try:
            b.resize(500, 800)
            b.go("/settings")
            b.wait("the window is narrow", "innerWidth <= 700")
            b.wait_equal("the listed events", both, listed)
            b.expect("the page fits", fits)
            b.click("Remove hidden events", "button('Remove hidden events')")
            b.wait("the dialog", "seen(dialog())")
            b.expect("the page still fits", fits)
            b.expect("the dialog fits", "dialog().getBoundingClientRect().left >= 0"
                     " && dialog().getBoundingClientRect().right <= innerWidth")
            t.close_dialog()
        finally:
            b.resize(1200, 900)
    with t.step("Remove hidden events asks first; Cancel keeps them"):
        b.click("Remove hidden events", "button('Remove hidden events')")
        b.wait_equal("the question", "Remove 2 old events?", "text(dialog()?.querySelector('h2'))")
        b.expect("the explanation", "text(dialog()).includes('Their tasks are kept. This cannot be undone.')")
        b.click("Cancel", "button('Cancel', dialog())")
        b.wait("the dialog is closed", "!dialog()")
        b.reload()
        b.wait_equal("the listed events", both, listed)
    with t.step("Remove empties the list without loading the page again"):
        b.js("void (window.__before = true)")
        b.click("Remove hidden events", "button('Remove hidden events')")
        b.click("Remove", "button('Remove', dialog())")
        b.wait("the text", f"!dialog() && {none}")
        b.expect("the button is gone", "!button('Remove hidden events')")
        b.expect("it is the same page", "window.__before")
        b.reload()
        b.wait("the same after a reload", none)
    with t.step("the task of the events is still in All"):
        b.go()
        b.wait("the task", "done('Souvenirs')")


def completed(t):
    """The completed tasks in the settings: the setting, Uncheck, Delete and Undo (TK016)."""
    b = t.b
    hostile = "<img src=x onerror=alert(1)> done"
    long = "L" * 120
    t.in_new_tag("finished", "Finished chore", hostile, long)
    for title in ("Finished chore", hostile, long):
        b.click(f"the checkbox of {title[:20]!r}", "boxOf(active(a))", title)
        b.wait(f"{title[:20]!r} is done", "done(a)", title)
    section = "document.getElementById('completed-heading')?.parentElement"
    select = "document.getElementById('keep-completed')"
    rows = f"all('.completed-task', {section})"
    row = f"{rows}.find((li) => text(li.querySelector('.completed-title')).startsWith(a))"
    summary = f"text({section}?.querySelector('summary'))"
    fits = "document.documentElement.scrollWidth <= innerWidth"

    def choose(value):
        b.click("the select", select)
        b.click(f"the option {value}", f"{select}.querySelector(`option[value=${{a}}]`)", value)
        b.press(ESCAPE)

    def open_list():
        b.wait("the list", f"{section}?.querySelector('details')")
        if not b.js(f"{section}.querySelector('details').open"):
            b.click("the summary", f"{section}.querySelector('summary')")
        b.wait("the list is open", f"{section}.querySelector('details').open")

    def shoot(name):
        b.js(f"{section}.scrollIntoView({{block: 'start'}})")
        b.settle()
        print(f"          screenshot: {b.screenshot(f'completed {name}')}")

    with t.step("the section has the setting, One month at first, and the list closed"):
        b.go("/settings")
        b.wait_equal("the heading", "Completed tasks", f"text({section}?.querySelector('h2'))")
        b.wait_equal("the setting", "month", f"{select}?.value")
        b.wait_equal("the summary", "Completed in the last month", summary)
        b.expect("the list is closed", f"!{section}.querySelector('details').open")
        b.expect("the tasks are not shown yet", f"!seen({rows}[0])")
    with t.step("the list has the checked tasks with the day; the hostile title is text"):
        open_list()
        b.wait("the three tasks", f"{row} && {row.replace('(a)', '(b)')}", "Finished chore", long)
        b.expect("the hostile title is text", f"{row}", hostile)
        b.expect("no image", f"!{section}.querySelector('img')")
        b.wait_equal("the tag", ["finished"], f"all('.task-tag', {row}).map(text)", "Finished chore")
        b.expect("the day, and no #",
                 f"/Today|\\d/.test(text({row})) && !text({row}).includes('#')", "Finished chore")
    with t.step("screenshots at 1200 and 500 pixels; the page fits the narrow window"):
        shoot("1200")
        try:
            b.resize(500, 800)
            b.wait("the window is narrow", "innerWidth <= 700")
            b.settle()
            b.expect("the page fits", fits)
            b.expect("each row fits",
                     f"{rows}.every((li) => li.getBoundingClientRect().right <= innerWidth)")
            shoot("500")
        finally:
            b.resize(1200, 900)
    with t.step("Never remove is saved, says so and survives a reload"):
        choose("never")
        b.wait("the note", f"text({section}).includes('Completed tasks are kept until you delete them.')")
        b.wait_equal("the summary", "All completed tasks", summary)
        b.reload()
        b.wait_equal("the setting after a reload", "never", f"{select}?.value")
        b.wait_equal("the summary after a reload", "All completed tasks", summary)
    with t.step("One month again is saved with the note about 24 hours"):
        choose("month")
        b.wait("the note", f"text({section}).includes('removed in 24 hours')")
        b.reload()
        b.wait_equal("the setting after a reload", "month", f"{select}?.value")
    with t.step("Uncheck takes the task out of the list; it is open again"):
        open_list()
        b.click("Uncheck", f"button('Uncheck', {row})", "Finished chore")
        b.wait("the row is gone", f"!{row}", "Finished chore")
        b.expect("the other rows are still there", row, long)
    with t.step("the list stays open after Uncheck"):
        b.expect("the list is open", f"{section}.querySelector('details').open")
    with t.step("Delete shows Undo; Undo brings the task back"):
        open_list()
        b.click("Delete", f"button('Delete', {row})", hostile)
        b.wait("the row is gone", f"!{row}", hostile)
        b.wait("the Undo banner", f"button('Undo', {section})")
        b.click("Undo", f"button('Undo', {section})")
        b.wait("the banner is gone", f"!button('Undo', {section})")
        open_list()
        b.wait("the row is back", row, hostile)
        b.expect("still no image", f"!{section}.querySelector('img')")
        b.reload()
        open_list()
        b.wait("the same after a reload", f"{row} && !{row.replace('(a)', '(b)')}", hostile, "Finished chore")
    with t.step("the unchecked task is open in its tag view"):
        b.go()
        b.wait("the open task", "active('Finished chore')")


def pauses(t):
    """Select all in the list of repeating tasks to pause, in events and templates (EV001, EV002)."""
    b = t.b
    b.go()
    other = t.app.login(t.password)
    # Repeating tasks of other scenarios would be in the list too.
    for task in t.call("list_recurring_tasks", other):
        t.call("delete_task", other, task=task["id"])
    t.in_new_tag("pausing", "Not repeating")
    # The button, and the title and tick of every task in the list.
    listed = """[text(dialog()?.querySelector('.pause-all')),
        all('.event-pauses label', dialog()).map((el) => [text(el.querySelector('span')), el.querySelector('input').checked])]"""
    tasks = ["Water the plants", "Feed the cat", "Vacuum"]

    def shows(button, *ticked):
        """The button reads `button`, and only the tasks `ticked` are ticked."""
        b.wait(f"all {len(tasks)} tasks are listed", "all('.event-pauses label', dialog()).length === a", len(tasks))
        order = b.js("all('.event-pauses label span:not(.muted)', dialog()).map(text)")
        b.wait_equal("the button and the ticked tasks", [button, [[name, name in ticked] for name in order]], listed)

    def press(label):
        b.click(label, "button(a, dialog())", label)

    def tick(title):
        b.click(f"the checkbox of {title}", "all('.event-pauses label', dialog())"
                ".find((el) => text(el.querySelector('span')) === a).querySelector('input')", title)

    def add_tag(prefix):
        b.click("the + button", "dialog().querySelector('.tag-add')")
        b.type("the tag field", f"document.getElementById('{prefix}-tag-input')", "pausi")
        b.wait_equal("the tags to choose", ["pausing"], f"options('{prefix}-tag-list')")
        b.press(DOWN)
        b.press(ENTER)
        b.wait_equal("the chosen tag", 1, "all('.chip', dialog()).length")

    def select(field, name):
        """Select all, untick one, Select all, Select none: the dialog stays as it is."""
        shows("Select all")
        press("Select all")
        shows("Select none", *tasks)
        tick("Feed the cat")
        shows("Select all", "Water the plants", "Vacuum")
        press("Select all")
        shows("Select none", *tasks)
        press("Select none")
        shows("Select all")
        b.settle()
        b.expect("the form was not sent", "!!dialog() && !all('.error-banner', dialog()).some(seen)")
        b.expect("the typed name is still there", f"value('{field}') === a", name)

    def open_edit():
        b.right_click("the event in the pane", "paneEvent('All paused')")
        b.choose("Edit")
        b.wait("the dialog has loaded", "button('Save', dialog()) && !button('Save', dialog()).disabled")

    with t.step("without repeating tasks there is no Select all, only No recurring tasks."):
        press_new = "button('Create new Event')"
        b.click("Create new Event", press_new)
        b.wait_equal("the list", ["", [], "No recurring tasks."],
                     f"[...{listed}, text(dialog()?.querySelector('.event-pauses p'))]")
        t.close_dialog()
    for title in tasks:
        t.call("create_task", other, title=title, due_date="2031-03-03", start_date="", view="all", recur="weekly", recur_weekday="1")
    b.reload()
    with t.step("Select all ticks every repeating task, Select none unticks them, and the form is not sent"):
        b.click("Create new Event", press_new)
        t.replace_text("the name", "event-name", "All paused")
        select("event-name", "All paused")
    with t.step("an event created with Select all pauses all of them"):
        for field in ("event_start", "event_end"):
            b.click(f"the {field} button", f"document.getElementById('{field}_button')")
            b.click("today", "dialog().querySelector('.calendar-day.today')")
            b.wait("the calendar is closed", "!dialog().querySelector('.calendar')")
        add_tag("event")
        press("Select all")
        press("Create")
        b.wait_path("/[?]view=event:[0-9a-f-]{36}")
        paused = "all('main p.muted').map(text).find((line) => line.endsWith(' paused'))?.split(' · ').pop()"
        b.wait_equal("the event page", "3 tasks paused", paused)
        b.reload()
        b.wait_equal("the same after a reload", "3 tasks paused", paused)
    with t.step("Edit shows them ticked, and without one of them the event pauses the others"):
        open_edit()
        shows("Select none", *tasks)
        tick("Vacuum")
        press("Save")
        b.wait("the dialog is closed", "!dialog()")
        b.wait_equal("the event page", "2 tasks paused", paused)
        open_edit()
        shows("Select all", "Water the plants", "Feed the cat")
        t.close_dialog()
    with t.step("Select all in an event template does the same and is saved"):
        b.command("WebDriver:Navigate", {"url": b.base + "/templates"})
        b.wait("the code of the page runs", "codeRuns()")
        b.click("the button for a new event template",
                "document.getElementById('event-templates-heading').parentElement.querySelector(':scope > button')")
        t.replace_text("the name", "event-template-name", "Pauses all")
        t.replace_text("the length", "event-template-length", "3")
        select("event-template-name", "Pauses all")
        add_tag("event-template")
        press("Select all")
        press("Save")
        b.wait("the dialog is closed", "!dialog()")
        b.command("WebDriver:Refresh")
        b.wait("the code of the page runs", "codeRuns()")
        b.click("Edit", "button('Edit', all('.template-item').find((el) => text(el).startsWith('Pauses all')))")
        b.wait_equal("the name", "Pauses all", "value('event-template-name')")
        shows("Select none", *tasks)
        t.close_dialog()


def rename_tag(t):
    """Renaming a tag (TA004)."""
    b = t.b
    b.go()
    t.add_task("Under the sub tag #renaming/mail")
    t.add_task("Under the main tag #renaming")
    b.click("the tag in the pane", "paneTag('renaming')")
    b.wait_path("/[?]view=tag:[0-9a-f-]{36}")
    address = b.js("location.search")
    b.wait("both tasks", "activeRows().length === 2")

    def all_follow(main, sub):
        """The pane, the rows and the open tag view have the new names, saved too."""
        for _ in range(2):
            b.wait("the pane has the name", "paneTag(a)?.ariaCurrent === 'page'", main)
            b.wait_equal("the tags of the rows", [[main], [f"{main}/{sub}"]],
                         "['main', 'sub'].map((k) => all('.task-tag', active(`Under the ${k} tag`)).map(text))")
            b.wait_equal("the sub tags line", [f"{main}/{sub}"], "all('.sub-tags a').map(text)")
            b.expect("the old name is nowhere", "!document.querySelector('main').innerText.includes('renaming')")
            b.expect("the address is the same", "location.search === a", address)
            b.reload()

    with t.step("a main tag typed with # is renamed, its sub tag follows"):
        b.right_click("the tag in the pane", "paneTag('renaming')")
        b.choose("Rename")
        b.wait_equal("the heading", "Rename tag renaming", "text(dialog()?.querySelector('h2'))")
        b.wait_equal("the old name in the field", "renaming", "document.getElementById('tag-new-name').value")
        t.replace_text("the new name", "tag-new-name", "#renamed")
        b.click("Save", "button('Save', dialog())")
        b.wait("the dialog is closed", "!dialog()")
        all_follow("renamed", "mail")
    with t.step("a sub tag is renamed under its parent"):
        b.right_click("the sub tag", "document.querySelector('.sub-tags a')")
        b.choose("Rename")
        b.wait_equal("the old name in the field", "mail", "document.getElementById('tag-new-name')?.value")
        b.wait("its parent is shown", "text(dialog()).includes('Sub tag of renamed')")
        t.replace_text("the new name", "tag-new-name", "post" + ENTER)
        b.wait("the dialog is closed", "!dialog()")
        all_follow("renamed", "post")


def delete_tag(t):
    """Deleting a tag and what depends on it (TA004)."""
    b = t.b
    b.go()
    t.add_task("Keeps the other tag #staying")
    t.add_task("Stays without its sub tag #leaving/mail")
    t.add_task("Stays without its tag #leaving")
    other = t.app.login(t.password)
    leaving, staying = t.tag_handle("leaving"), t.tag_handle("staying")
    hostile = "<img src=x onerror=document.title='X'>"
    shown = t.add_view(other, "Only leaving", leaving)
    t.add_view(other, hostile, leaving)
    t.add_view(other, "Both tags", f"{leaving} {staying}")
    t.add_event(other, "Leaving event", leaving)
    t.add_event(other, "Staying event", f"{leaving} {staying}")
    b.go(f"/?view=custom:{shown}")
    # The lists of the dialog, by their headings.
    lists = ("dialog() && Object.fromEntries(all('ul', dialog()).map((ul) =>"
             " [text(ul.previousElementSibling), all('li', ul).map(text).sort()]))")
    subs = "These sub tags are deleted too:"
    gone = "These have no other rule or tag, so they are deleted too:"
    kept = "These also use the tag. They are kept, without it:"
    expected = {
        subs: ["leaving/mail"],
        gone: sorted(["View Only leaving", f"View {hostile}", "Event Leaving event"]),
        kept: ["Event Staying event", "View Both tags"],
    }
    pane = ("[paneTag('leaving'), paneLink('Only leaving'), paneLink(a), paneEvent('Leaving event'),"
            " paneTag('staying'), paneLink('Both tags'), paneEvent('Staying event')].map(Boolean)")

    def open_delete():
        b.right_click("the tag in the pane", "paneTag('leaving')")
        b.choose("Delete")
        b.wait_equal("the heading", "Delete tag leaving?", "text(dialog()?.querySelector('h2'))")

    with t.step("the dialog lists the sub tags, what is deleted too and what is kept"):
        open_delete()
        b.wait_equal("the lists", expected, lists)
        b.expect("it counts the tasks", "text(dialog()).includes('It is taken off 2 tasks. The tasks are kept.')")
    with t.step("a view name with markup is shown as text"):
        b.expect("no image was made of it", "!dialog().querySelector('img') && !document.querySelector('#left-pane img')")
        b.expect("the name is in the pane", "!!paneLink(a)", hostile)
        b.expect("its script did not run", "document.title !== 'X'")
    with t.step("Cancel changes nothing"):
        b.click("Cancel", "button('Cancel', dialog())")
        b.wait("the dialog is closed", "!dialog()")
        b.reload()
        b.wait_equal("everything is in the pane", [True] * 7, pane, hostile)
    more = expected | {gone: sorted([*expected[gone], "View Made meanwhile"])}
    with t.step("a view that another device makes while the question is open: the server refuses it, everything is back"):
        open_delete()
        b.wait_equal("the lists", expected, lists)
        t.add_view(other, "Made meanwhile", leaving)
        b.click("Delete", "button('Delete', dialog())")
        b.wait_path("/[?]view=today")
        b.wait_equal("the message", "The server did not accept a change made on this device: "
                     "What uses the tag has changed. Check the list and confirm again.×",
                     "text(document.querySelector('.error-banner.sync-notice'))")
        b.wait("the new view is in the pane", "paneLink('Made meanwhile')")
        b.wait_equal("everything is in the pane", [True] * 7, pane, hostile)
        b.click("×", "button('×', document.querySelector('.error-banner.sync-notice'))")
        b.wait("the message is gone", "!document.querySelector('.sync-notice')")
        b.go(f"/?view=custom:{shown}")
        b.expect("it stays away", "!document.querySelector('.sync-notice')")
    with t.step("a view that arrives while the question is open: nothing is deleted, the list is new"):
        open_delete()
        b.wait_equal("the lists", more, lists)
        t.add_view(other, "Arrived meanwhile", leaving)
        b.synced()
        b.click("Delete", "button('Delete', dialog())")
        b.wait_equal("the message", "What uses the tag has changed. Check the list and confirm again.",
                     "text(dialog()?.querySelector('.error-banner'))")
        more[gone] = sorted([*more[gone], "View Arrived meanwhile"])
        b.wait_equal("the new lists", more, lists)
        b.wait("the new view is in the pane", "paneLink('Arrived meanwhile')")
        b.wait_equal("everything is in the pane", [True] * 7, pane, hostile)
    with t.step("Delete removes the listed ones and leaves the deleted view for Today"):
        b.click("Delete", "button('Delete', dialog())")
        b.wait_path("/[?]view=today")
        b.wait("the dialog is closed", "!dialog()")
        for _ in range(2):
            b.wait_equal("the pane", [False] * 4 + [True] * 3, pane, hostile)
            b.expect("the new views are gone", "!paneLink('Made meanwhile') && !paneLink('Arrived meanwhile')")
            b.reload()
    with t.step("the tasks stay, without the tag"):
        b.go()
        tasks = {"Keeps the other tag": ["staying"], "Stays without its tag": [], "Stays without its sub tag": []}
        for task, left in tasks.items():
            b.wait_equal(f"the tags of {task!r}", left, "active(a) ? all('.task-tag', active(a)).map(text) : null", task)


def handle_of(t, title):
    """The drag handle of a row."""
    return t.b.wait(f"the handle of {title!r}", "active(a)?.querySelector('.drag-handle')", title)


# The place that makes a subtask independent: there only while one is dragged.
ZONE = "document.querySelector('.drop-zone')"


def drop_place(t, source, target):
    """Where to point at, once `source` is being dragged: the row `target`, or the
    zone without a target. The zone must be there for a subtask only."""
    b = t.b
    if b.js("parentName(a)", source):
        b.wait_equal("the zone", "Drop here to make it a task of its own", f"seen({ZONE}) && text({ZONE})")
    else:
        b.expect("there is no zone for a task that is no subtask", f"!{ZONE}")
    if target is None:
        return b.wait("the zone", ZONE)
    return b.wait(f"the row {target!r}", "titleOf(active(a))", target)


def drag_with_finger(t, source, target=None):
    """A long press on the handle of one row, then a move onto another row (or the
    zone). Touch dragging is the app's own code on pointer events, so all of this is
    real input."""
    try:
        t.b.pointer([
            {"type": "pointerMove", "origin": handle_of(t, source), "x": 0, "y": 0, "duration": 0},
            {"type": "pointerDown", "button": 0},
            {"type": "pause", "duration": 600},  # the app's long press is 500 ms
        ], kind="touch")
        place = drop_place(t, source, target)
        t.b.pointer([{"type": "pointerMove", "origin": place, "x": 0, "y": 0, "duration": 100}], kind="touch")
    finally:
        t.b.pointer([{"type": "pointerUp", "button": 0}], kind="touch")


def drag_with_mouse(t, source, target=None):
    """Drags the handle of one row onto another row, or onto the zone, with the mouse
    (HTML drag and drop).

    Press and moves are real input: Firefox itself starts the drag and sends the
    trusted `dragstart` and `dragover` events. Marionette can't drop, though: on
    release it ends the drag without a `drop` event. So only that last event is made
    in JavaScript, under the same condition as in a browser: the page must have
    accepted the last real `dragover` on the target.
    """
    b = t.b
    # The row stops the event on its way up, so it is watched on its way down.
    b.js("""void (window.__over = null, window.__watching ||= (
        document.addEventListener('dragover', (ev) => { window.__over = ev; }, true), true))""")
    handle = handle_of(t, source)
    accepts = "active(a)" if target else ZONE

    def move(origin, x, y, duration):
        return {"type": "pointerMove", "origin": origin, "x": x, "y": y, "duration": duration}

    try:
        b.pointer([
            move(handle, 0, 0, 0), {"type": "pointerDown", "button": 0},
            move(handle, 6, 6, 40), move(handle, 12, 12, 40),
        ])
        b.wait("the page knows about the drag", f"document.querySelector('.drop-target') || {ZONE}")
        place = drop_place(t, source, target)
        b.pointer([move(place, 0, 0, 100), move(place, 5, 0, 40)])
        if target:
            b.expect("the target row is marked as a place to drop",
                     "active(a).classList.contains('drop-target')", target)
        b.wait("the page accepts a drop there",
               f"__over?.isTrusted && __over.defaultPrevented && {accepts}.contains(__over.target)", target)
        b.js("""void __over.target.dispatchEvent(new DragEvent('drop', {
            bubbles: true, cancelable: true, clientX: __over.clientX, clientY: __over.clientY}))""")
    finally:
        b.pointer([{"type": "pointerUp", "button": 0}])


def subtasks(t):
    """Subtasks: dragging (TK010) and completing the parent (TK009)."""
    b = t.b
    t.in_new_tag("nesting", "Parent", "Touched", "Dragged")
    moved = "all('.move-banner span').map(text)[0]"
    with t.step("a long press on the handle and a move with the finger make a subtask"):
        drag_with_finger(t, "Touched", "Parent")
        b.wait_equal("the banner", "Moved to subtasks of Parent.", moved)
        b.wait_equal("its parent", "Parent", "parentName('Touched')")
        b.reload()
        b.wait_equal("the same after a reload", "Parent", "parentName('Touched')")
    with t.step("dragging with the mouse makes a subtask, Undo takes it back"):
        drag_with_mouse(t, "Dragged", "Parent")
        b.wait_equal("the banner", "Moved to subtasks of Parent.", moved)
        b.wait_equal("its parent", "Parent", "parentName('Dragged')")
        b.click("Undo", "button('Undo')")
        b.wait_equal("its parent after Undo", "", "active('Dragged') ? parentName('Dragged') : null")
        b.reload()
        b.wait_equal("the same after a reload", "", "active('Dragged') ? parentName('Dragged') : null")
    own = "active(a) ? parentName(a) : null"
    with t.step("a subtask dropped with the mouse on the zone becomes a task of its own, also after a reload"):
        b.expect("the zone is not there before", f"!{ZONE}")
        drag_with_mouse(t, "Touched")
        b.wait_equal("the banner", "Now a task of its own.", moved)
        b.wait_equal("it has no parent", "", own, "Touched")
        b.expect("the zone is gone", f"!{ZONE}")
        b.reload()
        b.wait_equal("the same after a reload", "", own, "Touched")
    with t.step("Make subtask of… lists the possible parents only, and a chosen one gets the task"):
        b.right_click("the row", "titleOf(active('Dragged'))")
        b.expect("Make independent is not offered", "!menuItem('Make independent')")
        b.press(ESCAPE)
        for name in ("Touched", "Dragged"):
            b.right_click("the row", "titleOf(active(a))", name)
            b.choose("Make subtask of…")
            choices = "all('.parent-choices button', dialog()).map(text)"
            b.wait("the choices", f"{choices}.includes('Parent')")
            # The task itself, and the second time also a task that is a subtask by then.
            hidden = ["Touched"] if name == "Touched" else ["Touched", "Dragged"]
            b.expect("no impossible parent is listed", f"!{choices}.some((el) => a.includes(el))", hidden)
            b.type("the filter", "document.getElementById('parent-filter')", "pAREN")
            b.wait_equal("the filtered choices", ["Parent"], choices)
            b.click("Parent", "button('Parent', dialog())")
            b.wait("the dialog is closed", "!dialog()")
            b.wait_equal("the banner", "Moved to subtasks of Parent.", moved)
            b.wait_equal("its parent", "Parent", "parentName(a)", name)
        b.reload()
        b.wait_equal("the same after a reload", ["Parent"] * 2, "['Touched', 'Dragged'].map(parentName)")
    # Regression: the subtask's row is inside its parent's, whose menu opened instead.
    with t.step("a right click on a subtask offers Make independent"):
        b.right_click("the subtask", "titleOf(active('Dragged'))")
        b.expect("it is not in the menu", "!!menuItem('Make independent')")
    b.press(ESCAPE)
    b.wait("the menu is closed", "!document.querySelector('.context-menu')")
    with t.step("a right click on a subtask and Delete deletes the subtask only"):
        b.right_click("the subtask", "titleOf(active('Dragged'))")
        b.choose("Delete")
        b.wait("the subtask is gone", "!active('Dragged')")
        b.wait_equal("the tasks left", ["Parent", "Touched"], "names(activeRows())", timeout=1)
    b.click("Undo", "button('Undo')")
    b.wait("all tasks are back", "active('Parent') && parentName('Touched') && parentName('Dragged')")
    with t.step("Make independent in the menu opened with the keyboard does what it says, also after a reload"):
        b.js("boxOf(active('Dragged')).focus()")
        b.press(TAB)
        b.expect("the title has focus", "document.activeElement === titleOf(active('Dragged'))")
        b.press(SHIFT, F10)
        b.choose("Make independent")
        b.wait_equal("the banner", "Now a task of its own.", moved)
        b.wait_equal("it has no parent", "", own, "Dragged")
        b.reload()
        b.wait_equal("the same after a reload", "", own, "Dragged")
    with t.step("a finger can drop a subtask on the zone too, and Undo gives it its parent back"):
        drag_with_finger(t, "Touched")
        b.wait_equal("the banner", "Now a task of its own.", moved)
        b.wait_equal("it has no parent", "", own, "Touched")
        b.click("Undo", "button('Undo')")
        b.wait_equal("its parent after Undo", "Parent", "parentName('Touched')")
        b.reload()
        b.wait_equal("the same after a reload", "Parent", "parentName('Touched')")
    question = "text(dialog()?.querySelector('h2')) === 'Are all subtasks done?'"
    with t.step("checking the parent asks about its open subtasks; No leaves all open"):
        b.click("the parent's checkbox", "boxOf(active('Parent'))")
        b.wait("the question", question)
        b.click("No", "button('No', dialog())")
        b.wait("the question is closed", "!dialog()")
        b.expect("the parent is open and not ticked", "boxOf(active('Parent')).checked === false")
        b.reload()
        b.wait("the same after a reload", "active('Parent') && active('Touched')")
    with t.step("Yes completes the parent and its subtasks, and no other task"):
        b.click("the parent's checkbox", "boxOf(active('Parent'))")
        b.wait("the question", question)
        b.click("Yes", "button('Yes, complete all', dialog())")
        b.wait("both are completed", "done('Parent') && done('Touched')")
        b.reload()
        b.wait("the same after a reload", "done('Parent') && done('Touched')")
        b.wait_equal("the open tasks", ["Dragged"], "names(activeRows())")


# Where a drop on a row would go, by the class that shows it, on every row that has one.
SHOWN_DROPS = ("activeRows().flatMap((li) => ['drop-above', 'drop-below', 'drop-hover']"
               ".filter((name) => li.classList.contains(name)).map((name) => [text(titleOf(li)), name]))")
# The open tasks as listed, a subtask with its parent.
ORDER = "names(activeRows()).map((name) => parentName(name) ? `${parentName(name)}/${name}` : name)"


def drag_to_part(t, source, target, part, shows, finger=False, on=None):
    """Drags the handle of a row to the place `part` of the way down the row `target` (0 is
    its top, 1 its bottom, without its subtasks), with the mouse or a finger. The page must
    show the drop as the class `shows` on that row (or on the row `on`) and on no other, and
    then gets the drop. Without `shows` it must show nothing and take no drop.

    What is real input and what is not is explained at `drag_with_mouse` and
    `drag_to_section`. Besides that, in a drag with the mouse Marionette sends every
    `dragover` to the middle of what is under the pointer. So after a real one on the row,
    one at the right height is made in JavaScript. A finger is real input everywhere."""
    b = t.b
    kind = "touch" if finger else "mouse"
    expected = [[on or target, shows]] if shows else []
    if not finger:
        b.js("""void (window.__over = null, window.__watching ||= (
            document.addEventListener('dragover', (ev) => { window.__over = ev; }, true), true))""")

    def move(origin, x, y, duration):
        return {"type": "pointerMove", "origin": origin, "x": x, "y": y, "duration": duration}

    handle = handle_of(t, source)
    try:
        press = [move(handle, 0, 0, 0), {"type": "pointerDown", "button": 0}]
        if finger:
            b.pointer(press + [{"type": "pause", "duration": 600}], kind)
        else:
            b.pointer(press + [move(handle, 6, 6, 40), move(handle, 12, 12, 40)], kind)
        # The zone for a subtask moves the rows down when the drag starts.
        if b.js("parentName(a)", source):
            b.wait("the zone", ZONE)
        title = b.wait(f"the row {target!r}", "titleOf(active(a))", target)
        # From the middle of the title, where the pointer's place is counted from.
        away = b.js("""((row, part) => {
            const top = row.getBoundingClientRect().top;
            const nested = row.querySelector(':scope > .subtask-list');
            const end = nested ? nested.getBoundingClientRect().top : row.getBoundingClientRect().bottom;
            const title = titleOf(row).getBoundingClientRect();
            return Math.round(top + part * (end - top) - (title.top + title.bottom) / 2);
        })(active(a), b)""", target, part)
        b.pointer([move(title, 0, away, 100)], kind)
        if not finger:
            b.wait("the browser drags over the row", "__over?.isTrusted && active(a).contains(__over.target)", target)
            accepts = b.js("""((title, away) => {
                const x = title.left + 5, y = (title.top + title.bottom) / 2 + away;
                const place = document.elementFromPoint(x, y);
                window.__send = (name) => {
                    const ev = new DragEvent(name, {bubbles: true, cancelable: true, clientX: x, clientY: y});
                    place.dispatchEvent(ev);
                    return ev.defaultPrevented;
                };
                return __send('dragover');
            })(titleOf(active(a)).getBoundingClientRect(), b)""", target, away)
            if accepts != bool(shows):
                raise CheckFailed(f"the page {'accepts' if accepts else 'does not accept'} a drop there")
        if shows:
            b.wait_equal("where the drop goes", expected, SHOWN_DROPS)
            if not finger:
                b.js("void __send('drop')")
        else:
            b.settle()
            b.wait_equal("no place is shown", expected, SHOWN_DROPS)
    finally:
        b.pointer([{"type": "pointerUp", "button": 0}], kind)
    if not shows and not finger:
        b.js("void active(a).querySelector('.drag-handle').dispatchEvent(new DragEvent('dragend', {bubbles: true}))",
             source)
    b.wait_equal("nothing is marked after the drag", [], SHOWN_DROPS)


def order(t):
    """Changing the order by dragging and with Move up and Move down (TK017)."""
    b = t.b
    t.in_new_tag("sorting", "One", "Two", "Three", "Four")
    moved = "all('.move-banner span').map(text)[0] ?? null"

    def is_now(*expected):
        """The order at once and after a reload, without a banner."""
        b.wait_equal("the order", list(expected), ORDER)
        b.expect("no banner", "!all('.move-banner').some(seen)")
        b.reload()
        b.wait_equal("the same after a reload", list(expected), ORDER)

    with t.step("a drop with the mouse near the bottom edge of a row puts the task below it"):
        b.wait_equal("the newest is first", ["Four", "Three", "Two", "One"], ORDER)
        drag_to_part(t, "Four", "Two", 0.9, "drop-below")
        is_now("Three", "Two", "Four", "One")
    with t.step("near the top edge it goes above"):
        drag_to_part(t, "One", "Three", 0.1, "drop-above")
        is_now("One", "Three", "Two", "Four")
    with t.step("a finger does the same at both edges"):
        drag_to_part(t, "Four", "Three", 0.1, "drop-above", finger=True)
        is_now("One", "Four", "Three", "Two")
        drag_to_part(t, "One", "Two", 0.9, "drop-below", finger=True)
        is_now("Four", "Three", "Two", "One")
    with t.step("All has the same order"):
        here = b.js("location.pathname + location.search")
        b.go()
        ours = "names(activeRows()).filter((name) => ['One', 'Two', 'Three', 'Four'].includes(name))"
        b.wait_equal("the order in All", ["Four", "Three", "Two", "One"], ours)
        b.go(here)
    with t.step("in the middle of a row, with the mouse or a finger, the task still becomes a subtask;"
                " Undo gives it its place back"):
        for part, finger in ((0.4, False), (0.6, True)):
            drag_to_part(t, "Four", "Two", part, "drop-hover", finger=finger)
            b.wait_equal("the banner", "Moved to subtasks of Two.", moved)
            b.wait_equal("the subtask", ["Three", "Two", "Two/Four", "One"], ORDER)
            b.click("Undo", "button('Undo')")
            b.wait_equal("the order after Undo", ["Four", "Three", "Two", "One"], ORDER)
            b.reload()
    with t.step("a drop on the row itself changes nothing"):
        for part in (0.1, 0.5):
            drag_to_part(t, "Three", "Three", part, None)
        is_now("Four", "Three", "Two", "One")
    for source in ("Two", "One"):
        drag_to_part(t, source, "Three", 0.5, "drop-hover")
        b.wait_equal("its parent", "Three", "parentName(a)", source)
    b.reload()
    with t.step("subtasks change places within their parent, in the list and in its dialog"):
        b.wait_equal("the oldest is first", ["Four", "Three", "Three/One", "Three/Two"], ORDER)
        drag_to_part(t, "Two", "One", 0.1, "drop-above")
        is_now("Four", "Three", "Three/Two", "Three/One")
        drag_to_part(t, "Two", "One", 0.9, "drop-below", finger=True)
        is_now("Four", "Three", "Three/One", "Three/Two")
        drag_to_part(t, "One", "Two", 0.9, "drop-below")
        is_now("Four", "Three", "Three/Two", "Three/One")
        t.open_task("Three")
        b.wait_equal("the subtasks in the dialog", ["Two", "One"],
                     "all('.subtask-items li', dialog()).map((li) => text(li.querySelector('button')))")
        t.close_dialog()
    with t.step("a parent is only moved, in the whole row, and takes its subtasks along"):
        drag_to_part(t, "Three", "Four", 0.4, "drop-above")
        is_now("Three", "Three/Two", "Three/One", "Four")
        drag_to_part(t, "Three", "Four", 0.6, "drop-below", finger=True)
        is_now("Four", "Three", "Three/Two", "Three/One")
    t.add_task("Five")
    with t.step("over the subtasks of a row a task goes below all of them"):
        for finger in (False, True):
            drag_to_part(t, "Five", "Two", 0.5, "drop-below", finger=finger, on="Three")
            is_now("Four", "Three", "Three/Two", "Three/One", "Five")
            drag_to_part(t, "Five", "Four", 0.1, "drop-above")
            is_now("Five", "Four", "Three", "Three/Two", "Three/One")
    t.add_task("Six")
    drag_to_part(t, "Six", "Five", 0.5, "drop-hover")
    b.wait_equal("its parent", "Five", "parentName('Six')")
    with t.step("a subtask takes no place among those of another parent, nor among the tasks"):
        for finger in (False, True):
            for part in (0.1, 0.5, 0.9):
                drag_to_part(t, "Six", "Two", part, None, finger=finger)
        drag_to_part(t, "Six", "Four", 0.1, "drop-hover")
        b.wait_equal("it is a subtask of that row", "Four", "parentName('Six')")
        b.click("Undo", "button('Undo')")
        b.wait_equal("back", "Five", "parentName('Six')")
        b.reload()
        b.wait_equal("the order", ["Five", "Five/Six", "Four", "Three", "Three/Two", "Three/One"], ORDER)
    with t.step("a repeating task is only moved, in the whole row"):
        b.type("the create field", "document.getElementById('title')", "Weekly")
        b.click("the calendar button", "document.getElementById('date-popover-button')")
        b.click("the due date field", "document.getElementById('due_date_button')")
        b.click("today", "document.querySelector('.calendar-day.today')")
        b.wait("the calendar is closed", "!document.querySelector('.calendar')")
        b.click("Weekly", "all('option', document.getElementById('due_date_repeat_kind')).find((el) => text(el) === 'Weekly')")
        b.type("the create field", "document.getElementById('title')", ENTER)
        b.wait("the repeating task", "active('Weekly')?.querySelector('.task-repeat-text')")
        rest = ["Three", "Three/Two", "Three/One"]
        drag_to_part(t, "Weekly", "Four", 0.4, "drop-above")
        is_now("Five", "Five/Six", "Weekly", "Four", *rest)
        drag_to_part(t, "Weekly", "Four", 0.6, "drop-below", finger=True)
        is_now("Five", "Five/Six", "Four", "Weekly", *rest)
    steps = "menuItems().map(text).filter((label) => /^Move (up|down)$/.test(label))"
    with t.step("the context menu has Move up and Move down only where there is a row, and they work"):
        for title, items in (("Five", ["Move down"]), ("Four", ["Move up", "Move down"]), ("Three", ["Move up"]),
                             ("Two", ["Move down"]), ("One", ["Move up"]), ("Six", [])):
            b.right_click("the row", "titleOf(active(a))", title)
            b.wait_equal(f"the items for {title}", items, steps)
            b.press(ESCAPE)
            b.wait("the menu is closed", "!document.querySelector('.context-menu')")
        b.right_click("the row", "titleOf(active('Four'))")
        b.choose("Move down")
        is_now("Five", "Five/Six", "Weekly", "Four", *rest)
        b.right_click("the subtask", "titleOf(active('One'))")
        b.choose("Move up")
        is_now("Five", "Five/Six", "Weekly", "Four", "Three", "Three/One", "Three/Two")
    with t.step("they work with the keyboard, the next time from the new place"):
        for item, times, expected in (
            ("Move up", 2, ["Four", "Five", "Five/Six", "Weekly"]),
            ("Move down", 1, ["Five", "Five/Six", "Four", "Weekly"]),
        ):
            for _ in range(times):
                before = b.js(ORDER)
                b.js("boxOf(active('Four')).focus()")
                b.press(TAB)
                b.expect("the title has focus", "document.activeElement === titleOf(active('Four'))")
                b.press(SHIFT, F10)
                b.wait("the menu has focus", "menuItems().includes(document.activeElement)")
                for _ in range(len(b.js("menuItems()"))):
                    if b.js("text(document.activeElement) === a", item):
                        break
                    b.press(DOWN)
                b.expect("the item has focus", "text(document.activeElement) === a", item)
                b.press(ENTER)
                b.wait("the order is another one", f"JSON.stringify({ORDER}) !== a",
                       json.dumps(before, separators=(",", ":")))
            is_now(*expected, "Three", "Three/One", "Three/Two")
    with t.step("a completed task has neither, and a new task is above all"):
        b.click("its checkbox", "boxOf(active('Four'))")
        b.wait("it is completed", "done('Four')")
        b.right_click("the completed row", "titleOf(done('Four'))")
        b.wait_equal("the items", [], steps)
        b.press(ESCAPE)
        drag_to_part(t, "Weekly", "Five", 0.1, "drop-above")
        b.wait_equal("it is moved to the top", "Weekly", "names(activeRows())[0]")
        t.add_task("Newest")
        b.wait_equal("the new task is first", ["Newest", "Weekly", "Five"], "names(activeRows()).slice(0, 3)")


def new_subtask(t):
    """"Create subtask" in the context menu (TK009)."""
    b = t.b
    t.in_new_tag("making", "Alone", "Parent")
    field = "document.getElementById('menu-subtask')"

    def open_dialog(title):
        b.right_click("the row", "titleOf(active(a))", title)
        b.choose("Create subtask")
        b.wait_equal("the dialog", ["Create subtask", f"in: {title}", ""],
                     f"dialog() && [text(dialog().querySelector('h2')),"
                     f" text(dialog().querySelector('.new-subtask-parent')), {field}?.value]")
        b.wait("the title field has the focus", f"document.activeElement === {field}")

    with t.step("Create subtask opens a dialog, and Enter creates the subtask and closes it"):
        open_dialog("Parent")
        b.press(ENTER)
        b.settle()
        b.expect("without a title nothing happens", "!!dialog() && activeRows().length === 2")
        b.type("the title", field, "First child" + ENTER)
        b.wait("the dialog is closed", "!dialog()")
        b.wait_equal("the tasks", ["Parent", "Parent/First child", "Alone"], ORDER)
        b.reload()
        b.wait_equal("the same after a reload", ["Parent", "Parent/First child", "Alone"], ORDER)
    with t.step("the button does the same, and a #tag from the list goes on the subtask"):
        open_dialog("Parent")
        b.type("the title", field, "Second child #mak")
        b.wait_equal("the tag list", ["making"], "options('menu-subtask-list')")
        b.press(DOWN)
        b.press(ENTER)
        b.wait_equal("the completed text", "Second child #making", field + ".value.trim()")
        b.expect("nothing is created yet", "!!dialog() && !active('Second child')")
        b.click("the button", "button('Create subtask', dialog())")
        b.wait("the dialog is closed", "!dialog()")
        expected = ["Parent", "Parent/First child", "Parent/Second child", "Alone"]
        b.wait_equal("the tasks", expected, ORDER)
        b.reload()
        b.wait_equal("the same after a reload", expected, ORDER)
        b.wait_equal("the tags of both", [[], ["making"]],
                     "['First child', 'Second child'].map((name) => all('.task-tag', active(name)).map(text))")
    with t.step("a refused title shows its error in the dialog, and a changed one is taken"):
        open_dialog("Alone")
        b.type("the title", field, "Bad\u202etitle" + ENTER)
        b.wait("the error", "seen(dialog()?.querySelector('.field-error'))")
        b.expect("the dialog has the text still", f"{field}.value.startsWith('Bad')")
        b.press(CONTROL, "a")
        b.type("the title", field, "Good")
        b.wait("the error is gone", "!dialog().querySelector('.field-error')")
        b.press(ENTER)
        b.wait("the dialog is closed", "!dialog()")
        b.wait_equal("its parent", "Alone", "parentName('Good')")
    with t.step("Escape closes the dialog without a subtask, and the next one starts empty"):
        open_dialog("Alone")
        b.type("the title", field, "Never")
        t.close_dialog()
        open_dialog("Alone")
        t.close_dialog()
        b.reload()
        b.expect("no such task", "!active('Never') && activeRows().length === 5")
    with t.step("it is in the menu opened with the keyboard too"):
        b.js("boxOf(active('Alone')).focus()")
        b.press(TAB)
        b.press(SHIFT, F10)
        b.wait("the menu has focus", "menuItems().includes(document.activeElement)")
        b.expect("the item", "!!menuItem('Create subtask')")
        b.press(ESCAPE)
        b.wait("the menu is closed", "!document.querySelector('.context-menu')")
    with t.step("a subtask and a completed task don't offer it"):
        b.right_click("the subtask", "titleOf(active('Good'))")
        b.expect("not on a subtask", "menuItems().length > 0 && !menuItem('Create subtask')")
        b.press(ESCAPE)
        b.click("its checkbox", "boxOf(active('Good'))")
        b.wait("it is completed", "!active('Good')")
        b.click("its checkbox", "boxOf(active('Alone'))")
        b.wait("it is completed", "done('Alone')")
        b.right_click("the completed row", "titleOf(done('Alone'))")
        b.expect("not on a completed task", "menuItems().length > 0 && !menuItem('Create subtask')")
        b.press(ESCAPE)


# The phase section of an event view by its word, and the phase a row is shown in.
SECTION = "document.querySelector(`.phase-section[data-phase=\"${a}\"]`)"
PHASE_OF = "active(a)?.closest('.phase-section')?.dataset.phase ?? null"
PHASE_WORDS = ["before", "start_day", "during", "after"]
TARGETS = "all('.phase-section.drop-target').map((el) => el.dataset.phase)"


def drag_to_section(t, source, word, finger=False, accepted=True, targets=None):
    """Drags the handle of a row onto the heading of the phase section `word` (a
    place in the section outside its rows), with the mouse or a finger. With
    `accepted`, the section must be marked as a place to drop and take the drop;
    otherwise it must not, and the drag ends without a drop. `targets` are the
    phases whose sections must be marked while the mouse drags.

    A mouse drag that ends without a drop: Marionette sends no `dragend` on release
    (see `drag_with_mouse`), which a browser always does, so that one event is made
    in JavaScript on the handle."""
    b = t.b
    heading = f"{SECTION}?.querySelector('.phase-head h3')"
    handle = handle_of(t, source)
    if finger:
        try:
            t.b.pointer([
                {"type": "pointerMove", "origin": handle, "x": 0, "y": 0, "duration": 0},
                {"type": "pointerDown", "button": 0},
                {"type": "pause", "duration": 600},
            ], kind="touch")
            if accepted:
                b.wait("the section is a place to drop", f"{SECTION}.classList.contains('drop-target')", word)
            place = b.wait(f"the heading of {word}", heading, word)
            t.b.pointer([{"type": "pointerMove", "origin": place, "x": 0, "y": 0, "duration": 100}], kind="touch")
            if accepted:
                b.wait("the section under the finger is marked", f"{SECTION}.classList.contains('drop-hover')", word)
        finally:
            t.b.pointer([{"type": "pointerUp", "button": 0}], kind="touch")
        return
    b.js("""void (window.__over = null, window.__watching ||= (
        document.addEventListener('dragover', (ev) => { window.__over = ev; }, true), true))""")

    def move(origin, x, y, duration):
        return {"type": "pointerMove", "origin": origin, "x": x, "y": y, "duration": duration}

    try:
        b.pointer([
            move(handle, 0, 0, 0), {"type": "pointerDown", "button": 0},
            move(handle, 6, 6, 40), move(handle, 12, 12, 40),
        ])
        b.wait("the page knows about the drag", f"document.querySelector('.drop-target') || {ZONE}")
        if targets is not None:
            b.wait_equal("the marked sections", targets, TARGETS)
        place = b.wait(f"the heading of {word}", heading, word)
        b.pointer([move(place, 0, 0, 100), move(place, 5, 0, 40)])
        b.wait("the browser drags over the section", f"__over?.isTrusted && {SECTION}.contains(__over.target)", word)
        if accepted:
            b.expect("the section is marked as a place to drop", f"{SECTION}.classList.contains('drop-target')", word)
            b.wait("the page accepts a drop there", "__over.defaultPrevented")
            b.js("""void __over.target.dispatchEvent(new DragEvent('drop', {
                bubbles: true, cancelable: true, clientX: __over.clientX, clientY: __over.clientY}))""")
        else:
            b.settle()
            b.expect("the section is not a place to drop",
                     f"!{SECTION}.classList.contains('drop-target') && !__over.defaultPrevented", word)
    finally:
        b.pointer([{"type": "pointerUp", "button": 0}])
    if not accepted:
        b.js("void active(a).querySelector('.drag-handle').dispatchEvent(new DragEvent('dragend', {bubbles: true}))",
             source)
        b.wait("the drag has ended", f"!document.querySelector('.drop-target') && !{ZONE}")


def phase_moves(t):
    """Moving tasks between the phases of an event view (EV007); a checked repeating task leaving it (EV006)."""
    b = t.b
    t.in_new_tag("moving", "Mover", "Fingered", "Keyed", "Target", "Child", "Repeater")
    session = t.app.login(t.password)
    tag = t.tag_handle("moving")
    today = datetime.date.fromisoformat(b.js("new Date().toLocaleDateString('sv')"))
    start, end = today + datetime.timedelta(days=5), today + datetime.timedelta(days=8)
    handles = {name: b.wait(f"the handle of {name}", "titleOf(active(a)).id.replace('task-title-', '')", name)
               for name in ("Mover", "Child", "Target", "Repeater")}
    t.call("set_task_parent", session, task=handles["Child"], parent=handles["Target"])
    # Mover fits Before (the day before the start); Repeater too, and repeats weekly.
    day_before = (start - datetime.timedelta(days=1)).isoformat()
    t.call("update_task_dates", session, task=handles["Mover"], due_date=day_before, start_date="")
    t.call("update_task_dates", session, task=handles["Repeater"], due_date=day_before, start_date="",
               recur="interval", recur_n=7, recur_unit="day")
    trip = t.add_event(session, "Moving trip", tag, start.isoformat(), end.isoformat())
    other = t.add_event(session, "Other trip", tag, start.isoformat(), end.isoformat())
    banner = "all('.move-banner span').map(text)[0]"
    marker = "text(active(a)?.querySelector('.event-marker'))"
    due = "text(active(a)?.querySelector('.task-due'))"
    shown_due = b.js("((d, t) => d.slice(0, 4) === t.slice(0, 4) ? d.slice(5) : d)(a, b)",
                     day_before, today.isoformat())

    # Tall enough that every section is in the window: a pointer can't go past it.
    b.resize(1200, 1600)
    try:
        b.go(f"/?view=event:{trip}")
        b.wait_equal("every task starts in Before", ["before"] * 4,
                     f"['Mover', 'Fingered', 'Keyed', 'Target'].map((a) => {PHASE_OF})")
        with t.step("while a task is dragged with the mouse the other sections are places to drop, its own is not;"
                    " a drop on During moves it there, keeps its due date and shows the marker"):
            drag_to_section(t, "Mover", "during", targets=["start_day", "during", "after"])
            b.wait_equal("no section is marked after the drop", [], TARGETS)
            b.wait_equal("the banner", "Moved to During.", banner)
            b.wait_equal("its section", "during", PHASE_OF, "Mover")
            b.wait_equal("the marker", "Due date outside this phase", marker, "Mover")
            b.expect("the due date is the same", f"{due} === b", "Mover", shown_due)
            b.reload()
            b.wait_equal("the same after a reload", "during", PHASE_OF, "Mover")
            b.wait_equal("the due date after a reload", shown_due, due, "Mover")
        with t.step("its phase in the other event is unchanged"):
            b.go(f"/?view=event:{other}")
            b.wait_equal("Before in the other event", "before", PHASE_OF, "Mover")
            b.go(f"/?view=event:{trip}")
        with t.step("Undo in the banner puts the task back in its phase"):
            drag_to_section(t, "Mover", "after")
            b.wait_equal("the banner", "Moved to After.", banner)
            b.wait_equal("its section", "after", PHASE_OF, "Mover")
            b.click("Undo", "button('Undo')")
            b.wait_equal("back in During", "during", PHASE_OF, "Mover")
            b.wait("the banner is gone", f"!{banner}")
            b.reload()
            b.wait_equal("the same after a reload", "during", PHASE_OF, "Mover")
        with t.step("a drop on the empty part of a section (its No tasks.) moves the task too"):
            b.js("""void (window.__over = null, window.__watching ||= (
                document.addEventListener('dragover', (ev) => { window.__over = ev; }, true), true))""")
            empty = "[...(" + SECTION + ")?.querySelectorAll('p') ?? []].find((p) => text(p) === 'No tasks.')"
            b.wait("Start day is empty", empty, "start_day")
            handle = handle_of(t, "Mover")
            try:
                b.pointer([
                    {"type": "pointerMove", "origin": handle, "x": 0, "y": 0, "duration": 0},
                    {"type": "pointerDown", "button": 0},
                    {"type": "pointerMove", "origin": handle, "x": 6, "y": 6, "duration": 40},
                    {"type": "pointerMove", "origin": handle, "x": 12, "y": 12, "duration": 40},
                ])
                place = b.wait("No tasks.", empty, "start_day")
                b.pointer([{"type": "pointerMove", "origin": place, "x": 0, "y": 0, "duration": 100},
                           {"type": "pointerMove", "origin": place, "x": 3, "y": 0, "duration": 40}])
                b.wait("the page accepts a drop there",
                       f"__over?.isTrusted && __over.defaultPrevented && {empty}.contains(__over.target)", "start_day")
                b.js("""void __over.target.dispatchEvent(new DragEvent('drop', {
                    bubbles: true, cancelable: true, clientX: __over.clientX, clientY: __over.clientY}))""")
            finally:
                b.pointer([{"type": "pointerUp", "button": 0}])
            b.wait_equal("the banner", "Moved to On the start day.", banner)
            b.wait_equal("its section", "start_day", PHASE_OF, "Mover")
        with t.step("a long press on the grip and a drop on a section with the finger move the task"):
            drag_to_section(t, "Fingered", "after", finger=True)
            b.wait_equal("the banner", "Moved to After.", banner)
            b.wait_equal("its section", "after", PHASE_OF, "Fingered")
            b.reload()
            b.wait_equal("the same after a reload", "after", PHASE_OF, "Fingered")
        with t.step("a finger lifted outside every section changes nothing"):
            b.js("document.querySelector('.move-banner')?.remove()")
            try:
                t.b.pointer([
                    {"type": "pointerMove", "origin": handle_of(t, "Fingered"), "x": 0, "y": 0, "duration": 0},
                    {"type": "pointerDown", "button": 0},
                    {"type": "pause", "duration": 600},
                ], kind="touch")
                b.wait_equal("the other sections are marked", ["before", "start_day", "during"], TARGETS)
                place = b.wait("the event's name", "document.querySelector('.event-header h2')")
                t.b.pointer([{"type": "pointerMove", "origin": place, "x": 0, "y": 0, "duration": 100}], kind="touch")
            finally:
                t.b.pointer([{"type": "pointerUp", "button": 0}], kind="touch")
            b.wait_equal("no section is marked", [], TARGETS)
            b.settle()
            b.expect("no banner", f"!{banner}")
            b.reload()
            b.wait_equal("still in After", "after", PHASE_OF, "Fingered")
        with t.step("dropping on a task row still makes a subtask, and its phase stays"):
            drag_with_mouse(t, "Keyed", "Target")
            b.wait_equal("the banner", "Moved to subtasks of Target.", banner)
            b.wait_equal("its parent", "Target", "parentName('Keyed')")
            b.click("Undo", "button('Undo')")
            b.wait_equal("independent again", "", "active('Keyed') ? parentName('Keyed') : null")
            b.reload()
            b.wait_equal("still in Before", "before", PHASE_OF, "Keyed")
        with t.step("within a section a drop near an edge changes the order (TK017); a row of another section takes"
                    " no place next to it, only a subtask"):
            before = "activeRows().filter((li) => li.closest('[data-phase=\"before\"]')).map((li) => text(titleOf(li)))"
            b.wait_equal("the tasks in Before", ["Repeater", "Target", "Child", "Keyed"], before)
            drag_to_part(t, "Keyed", "Target", 0.1, "drop-above")
            b.wait_equal("the new order", ["Repeater", "Keyed", "Target", "Child"], before)
            b.reload()
            b.wait_equal("the same after a reload", ["Repeater", "Keyed", "Target", "Child"], before)
            for finger in (False, True):
                # The repeating task can't become a subtask either.
                drag_to_part(t, "Repeater", "Mover", 0.1, None, finger=finger)
            drag_to_part(t, "Keyed", "Mover", 0.1, "drop-hover")
            b.wait_equal("the banner", "Moved to subtasks of Mover.", banner)
            b.click("Undo", "button('Undo')")
            b.wait_equal("back in its place", ["Repeater", "Keyed", "Target", "Child"], before)
            b.right_click("the first row of the section", "titleOf(active('Repeater'))")
            b.expect("it can't move up", "!menuItem('Move up') && !!menuItem('Move down')")
            b.press(ESCAPE)
            b.wait("the menu is closed", "!document.querySelector('.context-menu')")
            b.reload()
        with t.step("a subtask dragged onto a section changes nothing, with the mouse and with the finger"):
            b.wait_equal("the subtask is under its parent", "Target", "parentName('Child')")
            drag_to_section(t, "Child", "during", accepted=False)
            b.settle()
            b.expect("no banner", f"!{banner}")
            drag_to_section(t, "Child", "during", finger=True, accepted=False)
            b.settle()
            b.expect("no banner", f"!{banner}")
            b.reload()
            b.wait_equal("still under its parent in Before", ["Target", "before"],
                         "[parentName('Child'), active('Child')?.closest('.phase-section')?.dataset.phase]")
        with t.step("a parent moved to another section takes its subtask along"):
            b.right_click("the parent", "titleOf(active('Target'))")
            b.choose("Move to During")
            b.wait_equal("the banner", "Moved to During.", banner)
            child = "[parentName('Child'), active('Child')?.closest('.phase-section')?.dataset.phase]"
            b.wait_equal("the subtask is under its parent in During", ["Target", "during"], child)
            b.reload()
            b.wait_equal("the same after a reload", ["Target", "during"], child)
            b.right_click("the parent", "titleOf(active('Target'))")
            b.choose("Move to Before")
            b.wait_equal("both back in Before", ["Target", "before"], child)
        move_items = "menuItems().map(text).filter((label) => label.startsWith('Move to'))"
        with t.step("the context menu, opened and used with the keyboard, has Move to for the other phases"):
            b.js("boxOf(active('Keyed')).focus()")
            b.press(TAB)
            b.expect("the title has focus", "document.activeElement === titleOf(active('Keyed'))")
            b.press(SHIFT, F10)
            b.wait_equal("the first item has focus", 0, "menuItems().indexOf(document.activeElement)")
            b.wait_equal("the items", ["Move to On the start day", "Move to During", "Move to After"], move_items)
            for _ in range(len(b.js("menuItems()"))):
                if b.js("text(document.activeElement) === 'Move to After'"):
                    break
                b.press(DOWN)
            b.expect("Move to After has focus", "text(document.activeElement) === 'Move to After'")
            b.press(ENTER)
            b.wait_equal("the banner", "Moved to After.", banner)
            b.wait_equal("its section", "after", PHASE_OF, "Keyed")
            b.reload()
            b.wait_equal("the same after a reload", "after", PHASE_OF, "Keyed")
            b.right_click("the row", "titleOf(active('Keyed'))")
            b.wait_equal("the items now", ["Move to Before", "Move to On the start day", "Move to During"], move_items)
            b.press(ESCAPE)
        with t.step("a subtask has no Move to"):
            b.right_click("the subtask", "titleOf(active('Child'))")
            b.expect("no Move to", f"{move_items}.length === 0")
            b.press(ESCAPE)
        with t.step("a checked repeating task whose next date is after its phase leaves the event view; unchecking brings it back"):
            b.wait_equal("Repeater is in Before", "before", PHASE_OF, "Repeater")
            b.click("its checkbox", "boxOf(active('Repeater'))")
            b.wait("it is no longer among the active tasks", "!active('Repeater') && done('Repeater')")
            b.reload()
            b.wait("the same after a reload", "!active('Repeater') && done('Repeater')")
            b.click("the completed row's checkbox", "boxOf(done('Repeater'))")
            b.wait_equal("back in Before", "before", PHASE_OF, "Repeater")
            b.expect("without a marker", f"!{marker}", "Repeater")
        with t.step("a completed row has no Move to"):
            b.click("its checkbox", "boxOf(active('Fingered'))")
            b.wait("it is completed", "done('Fingered')")
            b.right_click("the completed row", "titleOf(done('Fingered'))")
            b.expect("no Move to", f"{move_items}.length === 0")
            b.press(ESCAPE)
        with t.step("outside event views the menu has no Move to, and no section is a place to drop"):
            b.go(f"/?view=tag:{tag}")
            b.right_click("the row", "titleOf(active('Mover'))")
            b.expect("no Move to", f"{move_items}.length === 0")
            b.press(ESCAPE)
            b.expect("no phase sections", "!document.querySelector('.phase-section')")
    finally:
        b.resize(1200, 900)


def template_lines(t):
    """The task lines of event templates: Templates page, create-event dialog, due dates (EV002 update)."""
    b = t.b
    t.in_new_tag("lining", "Not in a template")
    session = t.app.login(t.password)
    tag = t.tag_handle("lining")
    today = datetime.date.fromisoformat(b.js("new Date().toLocaleDateString('sv')"))
    day = lambda n: today + datetime.timedelta(days=n)
    short = lambda date: date.isoformat() if date.year != today.year else date.isoformat()[5:]
    t.call("save_event_template", session, id="", name="Lined trip", length_days="", tags=tag, pauses="",
               tasks="during\t1\tSwim\nbefore\t2\tPack\nsub\t\tSocks\nstart_day\t0\tArrive\nduring\t30\tLong"
                     "\nafter\t0\tUnpack\nbefore\t\tSomeday")
    b.synced()  # see the known bugs of `devices`: a page may have read its list before
    t.call("save_event_template", session, id="", name="Small trip", length_days="2", tags=tag, pauses="",
               tasks="before\t1\tBook")
    b.synced()  # see the known bugs of `devices`: a page may have read its list before
    item = "all('.template-item').find((el) => text(el.querySelector('.template-text')) === a)"
    details = f"{item}?.querySelector('details')"
    phases = f"all('.template-phase-name', {item}).map(text)"
    with t.step("the Templates page lists the lines in a details element, open with at most five tasks"):
        b.command("WebDriver:Navigate", {"url": b.base + "/templates"})
        b.wait("the code of the page runs", "codeRuns()")
        b.wait_equal("the summaries", ["6 tasks", "1 task"],
                     f"['Lined trip', 'Small trip'].map((a) => text({details}?.querySelector('summary')))")
        b.expect("six tasks are closed, one is open",
                 f"!((a) => {details}.open)('Lined trip') && ((a) => {details}.open)('Small trip')")
        b.expect("the closed lines are not seen", f"!seen({item}.querySelector('.template-phase'))", "Lined trip")
        b.click("the summary", f"{details}.querySelector('summary')", "Lined trip")
        b.wait("open after a click", f"{details}.open && seen({item}.querySelector('.template-phase'))", "Lined trip")
        b.wait_equal("the phases in order", ["Before", "On the start day", "During", "After"], phases, "Lined trip")
    lines = ("all('.template-lines li', dialog()).map((li) => { const line = li.cloneNode(true);"
             " const when = line.querySelector('.muted'); when?.remove();"
             " return [text(line), when ? text(when) : null]; })")
    in_words = [["Pack", "2 days before the start"], ["Socks", None], ["Someday", None],
                ["Arrive", "On the start day"], ["Swim", "1 day after the start"],
                ["Long", "30 days after the start"], ["Unpack", "The day after the end"]]
    with t.step("the create-event dialog lists the lines by phase with their days before any date is chosen"):
        b.go()
        b.click("Create new Event", "button('Create new Event')")
        b.wait("the templates", "all('option', document.getElementById('event-template')).length >= 3")
        b.click("the template", "all('option', document.getElementById('event-template')).find((el) => text(el) === 'Lined trip')")
        b.wait_equal("the name", "Lined trip", "value('event-name')")
        b.wait_equal("the lines", in_words, lines)
        b.expect("the phases in order", "JSON.stringify(all('.template-phase-name', dialog()).map(text)) === "
                 "JSON.stringify(['Before', 'On the start day', 'During', 'After'])")
    with t.step("with a start date the lines show their due dates, After still its days"):
        t.pick_date("event_start", day(3))
        b.wait_equal("the lines", [["Pack", short(day(1))], ["Socks", None], ["Someday", None],
                                   ["Arrive", short(day(3))], ["Swim", short(day(4))], ["Long", short(day(33))],
                                   ["Unpack", "The day after the end"]], lines)
    want = {"Pack": day(1), "Arrive": day(3), "Swim": day(4), "Long": day(6), "Unpack": day(7)}
    with t.step("with an end date too, During is at most the last day and After has its date"):
        t.pick_date("event_end", day(6))
        b.wait_equal("the lines", [["Pack", short(day(1))], ["Socks", None], ["Someday", None],
                                   ["Arrive", short(day(3))], ["Swim", short(day(4))], ["Long", short(day(6))],
                                   ["Unpack", short(day(7))]], lines)
    with t.step("the created tasks have the due dates the dialog showed"):
        b.click("Create", "button('Create', dialog())")
        b.wait_path("/[?]view=event:[0-9a-f-]{36}")
        for title, date in [*want.items(), ("Someday", None), ("Socks", None)]:
            b.wait(f"the task {title}", "active(a)", title)
            t.open_task(title)
            b.wait_equal(f"the due date of {title}", date.isoformat() if date else "",
                         "dialog().querySelector('[name=detail_due]').value")
            t.close_dialog()


def offline(t):
    """Working without the server: the app opens, changes wait and arrive later (APP008, APP010)."""
    b = t.b
    two = t.second()
    t.in_new_tag("travelling", "Written before", "Unlike")
    view = b.js("location.pathname + location.search")
    two.b.go(view)
    two.b.wait("the tasks on the second device", "active('Written before') && active('Unlike')")
    with t.step("the service worker runs and has stored the files of the app, without a task"):
        b.wait("the worker is active and serves this page", """navigator.serviceWorker.getRegistration('/').then(
            (found) => found?.active?.state === 'activated' && found.scope === location.origin + '/'
                && found.active.scriptURL === location.origin + '/sw.js' && !!navigator.serviceWorker.controller)""")
        b.reload()  # a view with a task in it, loaded through the worker
        b.wait("the code is stored", f"{STORED}.then((all) => Object.keys(all).some((path) => path.endsWith('.wasm')))")
        stored = b.js(STORED)
        others = sorted(path for path in stored if not path.startswith("/pkg/"))
        expected = ["/", "/fonts/familjen-grotesk-latin-ext.woff2", "/fonts/familjen-grotesk-latin.woff2", "/icons/apple-touch-icon.png", "/icons/icon.svg", "/manifest.webmanifest", "/offline.css", "/offline.html"]
        if others != expected:
            raise CheckFailed(f"stored are {others}")
        if any("Written before" in text or "travelling" in text for text in stored.values()):
            raise CheckFailed("a stored file has a text of the owner")
        if "data-sync" not in stored["/"]:
            raise CheckFailed("the stored page is not the empty one")
    with t.app.stopped():
        with t.step("with the server stopped every page opens, and says nothing while nothing waits"):
            for path, wanted in (("/templates", "text(document.body).includes('Templates')"),
                                 ("/settings", "document.getElementById('restore-file')"),
                                 (view, "active('Written before')")):
                b.go(path)
                b.wait(f"the content of {path}", wanted)
                b.settle()
                b.expect("no notice", "!document.querySelector('.sync-notice')")
        with t.step("changes are made here, shown as waiting, and are there after a reload"):
            t.add_task("Written on the way")
            b.wait_equal("the notice", UNREACHABLE.format("1 change waits"), NOTICE)
            b.click("the checkbox", "boxOf(active('Written before'))")
            b.wait("it is done", "done('Written before')")
            b.wait_equal("the notice", UNREACHABLE.format("2 changes wait"), NOTICE)
            t.reload_page()
            b.wait_equal("the tasks", [["Unlike", "Written on the way"], ["Written before"]],
                         "[names(activeRows()).sort(), names(doneRows())]")
            b.wait_equal("the notice", UNREACHABLE.format("2 changes wait"), NOTICE)
        with t.step("the settings say so too; a backup has the waiting changes"):
            b.go("/settings")
            b.wait("the waiting changes", "text(document.getElementById('place-heading').parentElement).includes('2 changes wait to be sent.')")
            b.click("Download backup", "button('Download backup')")
            deadline = time.monotonic() + TIMEOUT
            while not any("Written on the way" in file.read_text() for file in b.downloads.glob("*.json")):
                if time.monotonic() > deadline:
                    raise CheckFailed("no backup with the task")
                time.sleep(POLL)
        with t.step("the second device changes other things at the same time"):
            two.open_task("Unlike")
            two.replace_text("the title", "detail-title", "Unlike anything" + TAB)
            two.saved()
            two.close_dialog()
            two.b.wait_equal("the notice", UNREACHABLE.format("1 change waits"), NOTICE)
        with t.step("the guide needs the server, and says so; its Try again stays there"):
            b.command("WebDriver:Navigate", {"url": b.base + "/doc/"})
            page = "[text(document.querySelector('h1')), location.pathname]"
            b.wait_equal("the page", ["You are offline", "/doc/"], page)
            b.expect("its stylesheet is used", "document.styleSheets[0]?.cssRules.length > 0")
            b.js("void (window.__before = true)")
            b.click("Try again", "button('Try again')")
            b.wait("a new page", "!window.__before && document.readyState === 'complete'")
            b.wait_equal("the page", ["You are offline", "/doc/"], page)
        with t.step("the address of the backup gives an error of the browser, not a stored page"):
            try:
                b.command("WebDriver:Navigate", {"url": b.base + "/settings/backup.json"})
            except MarionetteError as error:
                if "connectionFailure" not in str(error):
                    raise
            else:
                raise CheckFailed(f"a page was shown: {b.js('text(document.body)')[:100]!r}")
        b.go(view)
    with t.step("with the server back, both devices and the server have all changes, and nothing waits"):
        for browser in (b, two.b, b):
            browser.synced()
        for browser in (b, two.b):
            browser.wait_equal("the tasks", [["Unlike anything", "Written on the way"], ["Written before"]],
                               "[names(activeRows()).sort(), names(doneRows())]")
            browser.expect("no notice", "!document.querySelector('.sync-notice')")
        tasks = t.call("list_tasks", t.app.login(t.password), view="all")["active"]
        if not {"Unlike anything", "Written on the way"} <= {task["title"] for task in tasks}:
            raise CheckFailed("the server has other tasks")
    with t.step("a new version of a file is used and stored"):
        style = t.app.site / "pkg" / "bocka.css"
        style.write_text(style.read_text() + "\n.new-version-of-the-app{color:red}\n")
        t.reload_page()
        b.wait("the new style is used", "[...document.styleSheets].some((sheet) => [...sheet.cssRules].some((rule) => rule.selectorText === '.new-version-of-the-app'))")
        b.wait("it is stored", "caches.match('/pkg/bocka.css').then((file) => file.text()).then((text) => text.includes('new-version-of-the-app'))")


def devices(t):
    """Two devices at the same time (APP010)."""
    b = t.b
    two = t.second()
    t.in_new_tag("sharing", "First", "Second", "Third")
    view = b.js("location.pathname + location.search")
    order = b.js("names(activeRows())")
    with t.step("the tasks made here are on the other device, in the same order"):
        two.b.go(view)
        two.b.wait_equal("the tasks", order, "names(activeRows())")
    with t.step("a change made there arrives while nobody touches this page, within half a minute"):
        two.add_task("From the other device")
        b.wait("the task", "active('From the other device')", timeout=45)
    with t.step("what is being typed, and the cursor, stay when changes arrive"):
        b.type("the create field", "document.getElementById('title')", "Half a ti")
        two.add_task("Another one")
        two.b.synced()
        b.synced()
        b.wait("the task", "active('Another one')")
        b.expect("the text and the cursor", "document.activeElement.id === 'title' && document.activeElement.value === 'Half a ti'")
        b.press(CONTROL, "a")
        b.press(BACKSPACE)
    with t.step("sending a change draws nothing anew: the focus stays in the list"):
        with t.app.stopped():
            t.open_task("Second")
            t.replace_text("the title", "detail-title", "Second, changed" + TAB)
            t.saved()
            t.close_dialog()
            b.wait_equal("the notice", UNREACHABLE.format("1 change waits"), NOTICE)
            b.settle()
            b.js("void (window.__row = titleOf(active('Second, changed'))).focus()")
        b.synced()
        b.wait("no notice", f"!{NOTICE}")
        b.expect("the focus is still there", "document.activeElement === window.__row && document.contains(window.__row)")
    with t.step("closing the dialog of a task gives the focus back to its title"):
        t.open_task("Second, changed")
        t.close_dialog()
        time.sleep(0.5)
        b.expect("the title has the focus", "document.activeElement === titleOf(active('Second, changed'))")
    with t.step("an open dialog keeps what is typed; both changes of the task remain"):
        two.open_task("Third")
        two.b.type("the description", "document.getElementById('detail-description')", "From two")
        t.open_task("Third")
        b.press(END)
        b.type("the title", "document.getElementById('detail-title')", ", changed" + TAB)
        t.saved()
        t.close_dialog()
        b.synced()
        two.b.synced()
        two.b.wait("the title in the list", "active('Third, changed')")
        two.b.expect("the text and the cursor", "document.activeElement.id === 'detail-description' && document.activeElement.value === 'From two'")
        two.b.press(TAB)
        two.saved()
        two.close_dialog()
        two.b.synced()
        b.synced()
        t.open_task("Third, changed")
        b.wait("the description", "text(dialog().querySelector('.description-rendered')) === 'From two'")
        t.close_dialog()
    with t.step("the open Templates page shows a template that another device makes"):
        two.b.go("/templates")
        t.call("save_task_template", t.app.login(t.password), id="", text="Made elsewhere", description="",
               due_offset="", start_offset="")
        two.b.synced()
        two.b.wait("the template", "text(document.querySelector('main')).includes('Made elsewhere')", timeout=2)
    with t.step("the template is there after a reload"):
        two.b.reload()
        two.b.wait("the template", "text(document.querySelector('main')).includes('Made elsewhere')")
    with t.step("the open settings show a task that another device completes"):
        two.b.go("/settings")
        two.b.wait("the list", "document.querySelector('#completed-heading')?.parentElement.querySelector('details')")
        b.click("the checkbox", "boxOf(active('From the other device'))")
        b.wait("it is done", "done('From the other device')")
        b.synced()
        two.b.synced()
        two.b.wait("the task", "text(document.getElementById('completed-heading').parentElement).includes('From the other device')", timeout=2)
    with t.step("the completed task is there after a reload"):
        two.b.reload()
        two.b.wait("the task", "text(document.getElementById('completed-heading').parentElement).includes('From the other device')")
    with t.step("a task deleted here is gone there"):
        two.b.go(view)
        b.right_click("the task", "titleOf(active('First'))")
        b.choose("Delete")
        b.wait("it is gone", "!active('First')")
        b.synced()
        two.b.synced()
        two.b.wait("it is gone there", "!active('First') && active('Another one')")


def leaving(t):
    """Logging out deletes the copy on the device, and never silently a waiting change (APP010-A1, A2)."""
    b = t.b
    two = t.second()
    page = two.b
    log_out = "button('Log out') || button('Log out and lose the changes')"
    note = "text(all('.field-error').find(seen))"
    asks = ("1 change waits to be sent. The server doesn't take them now, and logging out deletes them.")

    def nothing_left():
        """No record and no text of a task is on the device, also without the server."""
        page.wait_path("/login.*")
        page.wait_equal("the records on the device", {}, RECORDS)
        with t.app.stopped():
            page.command("WebDriver:Navigate", {"url": page.base + "/?view=all"})
            page.wait("the page", "text(document.body).includes('your tasks are not on this device yet')")
            page.expect("no task", "!activeRows().length && !text(document.body).includes('Waits')")

    page.go()
    with t.app.stopped():
        with t.step("without the server Log out asks before it deletes a waiting change, and then can't end the session"):
            two.add_task("Waits for the server")
            page.go("/settings")
            page.click("Log out", log_out)
            page.wait_equal("the question", asks, note)
            page.click("the button", "button('Log out and lose the changes')")
            page.wait_equal("the answer", "The server can't be reached, so you are still logged in.", note)
            page.go()
            page.wait("the task is still there", "active('Waits for the server')")
    with t.step("with the server back Log out sends the change first and leaves nothing on the device"):
        page.go("/settings")
        page.click("Log out", log_out)
        nothing_left()
        b.go()
        b.wait("the task on the other device", "active('Waits for the server')")
    with t.step("a change that the server doesn't take is only deleted after a second press"):
        two = t.second()
        page.go("/settings")
        # Only syncing fails; logging out and asking for the session work.
        page.js("""void (window.__fetch = window.fetch, window.fetch = (...args) =>
            args[0] === '/sync' && args[1].body !== '{}' ? Promise.reject(new TypeError('refused')) : window.__fetch(...args))""")
        page.click("a theme", "document.querySelector('input[name=theme][value=system]')")
        page.click("the setting", "document.getElementById('keep-completed')")
        page.click("the option", "document.querySelector('#keep-completed option[value=never]')")
        page.press(ESCAPE)
        page.click("Log out", log_out)
        page.wait_equal("the question", asks, note)
        page.click("the button", "button('Log out and lose the changes')")
        nothing_left()
        b.go("/settings")
        b.wait_equal("the setting is unchanged", "month", "value('keep-completed')")
    with t.step("the next login brings the tasks back"):
        t.second()
        page.go()
        page.wait("the task", "active('Waits for the server')")


def thrown_out(t):
    """Ending the session of another device, and an expired one (APP010-A1)."""
    b = t.b
    page = t.second().b
    b.go()
    t.add_task("Kept or deleted")
    page.go()
    page.wait("the task", "active('Kept or deleted')")
    with t.step("an expired session keeps the tasks and the waiting changes, and asks for a login"):
        page.command("WebDriver:DeleteAllCookies")
        two = t.second_run
        two.add_task("Made without a session")
        page.wait_equal("the notice", "Log in again to sync this device. 1 change waits to be sent.Log in", NOTICE)
        page.click("Log in", "button('Log in')")
        page.wait_path("/login")
        # The page looks whether the session was ended elsewhere.
        page.wait("it has asked", "performance.getEntriesByType('resource').some((entry) => entry.name.endsWith('/sync') && entry.responseEnd)")
        page.settle()
        if not any("Made without a session" in text for text in page.js(RECORDS).values()):
            raise CheckFailed("the tasks were deleted from the device")
    with t.step("after the login the change is sent"):
        t.second()
        page.go()
        page.wait("both tasks", "active('Kept or deleted') && active('Made without a session')")
        b.synced()
        b.wait("the task on the first device", "active('Made without a session')")
    with t.step("Log out on all other devices deletes the tasks on the open page of the other device, not here"):
        b.go("/settings")
        b.click("the button", "button('Log out on all other devices')")
        b.wait_equal("the notice", "Logged out on all other devices.", "text(document.querySelector('.notice-banner'))")
        page.js("void window.dispatchEvent(new Event('focus'))")
        page.wait_path("/login")
        page.wait_equal("the records on the device", {}, RECORDS)
        b.go()
        b.wait("the tasks here", "active('Kept or deleted')")
    with t.step("it does so too when the app is only opened again later, or the login page"):
        for path in ("/", "/login"):
            t.second()
            page.go()
            page.wait("the task", "active('Kept or deleted')")
            page.command("WebDriver:Navigate", {"url": page.base + "/healthz"})
            b.go("/settings")
            b.click("the button", "button('Log out on all other devices')")
            b.wait_path("/settings[?]notice.*")
            page.command("WebDriver:Navigate", {"url": page.base + path})
            page.wait_path("/login.*")
            page.wait_equal(f"the records on the device after {path}", {}, RECORDS)


def other_data(t):
    """A server with another data file: nothing is replaced before the owner has chosen (APP010-A2)."""
    b = t.b
    kept = t.data.file.with_name("kept.redb")

    def swap(new):
        """The server runs with another data file; this browser logs in."""
        with t.app.stopped():
            new()
        b.command("WebDriver:Navigate", {"url": b.base + "/"})
        b.wait_path("/(setup|login.*)")
        is_new = b.js("location.pathname === '/setup'")
        t.fill_password("password", *["repeat"][:is_new])
        b.press(ENTER)
        b.wait_path("/")

    b.go()
    t.add_task("In the first file")
    b.synced()
    with t.step("with another data file the page says so, and the tasks stay on the device"):
        swap(lambda: t.data.file.rename(kept))
        b.wait("the notice", f"{NOTICE}.startsWith('The server has other data than this device, so nothing is synced.')")
        b.command("WebDriver:Navigate", {"url": b.base + "/?view=all"})
        b.wait("the task", "active('In the first file')")
        session = t.app.login(t.password)
        if t.app.call("list_tasks", session, view="all")["active"]:
            raise CheckFailed("tasks were sent to the other server")
    with t.step("the server's data is taken after a second press"):
        b.click("the first press", "button(\"Use the server's data\")")
        b.wait("the question", "button('Yes, delete the tasks on this device')")
        b.expect("the task is still there", "!!active('In the first file')")
        b.click("the second press", "button('Yes, delete the tasks on this device')")
        b.wait("no notice", "!document.querySelector('.sync-notice')")
        b.synced()
        if any(key.startswith("tasks ") for key in b.js(RECORDS)):
            raise CheckFailed("tasks are left on the device")
    with t.step("the list is empty at once, without loading the page again"):
        b.wait("the empty list", "!activeRows().length", timeout=2)
    with t.step("it is empty after a reload"):
        b.reload()
        b.wait("the empty list", "!activeRows().length")
    with t.step("with the first file back it is the same question, and the first tasks come back"):
        swap(lambda: kept.replace(t.data.file))
        b.click("the first press", "button(\"Use the server's data\")")
        b.click("the second press", "button('Yes, delete the tasks on this device')")
        b.wait("no notice", "document.getElementById('left-pane') && !document.querySelector('.sync-notice')")
        b.go()
        b.wait("the task", "active('In the first file')")


def mobile(t):
    """The narrow layout."""
    b = t.b
    try:
        b.resize(500, 800)
        b.go()
        pane = "seen(document.getElementById('left-pane'))"
        with t.step("the hamburger opens the pane, a link in it navigates and closes it"):
            b.wait("the window is narrow", "innerWidth <= 700")
            b.expect("the pane is hidden", f"!{pane}")
            b.click("the hamburger", "document.getElementById('menu-button')")
            b.wait("the pane is shown", pane)
            b.click("Tomorrow", "paneLink('Tomorrow')")
            b.wait_path("/[?]view=tomorrow")
            b.wait("the pane is hidden again", f"!{pane}")
        with t.step("the + button shows the create form with the cursor in it"):
            b.go()
            b.expect("the form is hidden", "!seen(document.getElementById('title'))")
            b.click("the + button", "document.getElementById('create-toggle')")
            b.wait("the field has focus",
                   "seen(document.getElementById('title')) && document.activeElement.id === 'title'")
            t.add_task("Made on a phone")
            b.reload()
            b.wait("the same after a reload", "active('Made on a phone')")
    finally:
        b.resize(1200, 900)


def theme(t):
    """The theme switch (APP007)."""
    b = t.b
    b.go("/settings")
    with t.step("the chosen theme is used at once and after a reload"):
        look = "[document.documentElement.dataset.theme, getComputedStyle(document.body).backgroundColor]"
        for value, colour in (("dark", "rgb(23, 25, 28)"), ("light", "rgb(255, 255, 255)")):
            b.click(f"the choice {value}", "document.querySelector(`input[name=theme][value=${a}]`)", value)
            b.wait_equal("theme and background", [value, colour], look)
            b.reload()
            b.wait_equal("the same after a reload", [value, colour], look)
            b.wait_equal("the chosen option", value, "document.querySelector('input[name=theme]:checked')?.value")


def guide(t):
    """The user guide of the running version at /doc, built with Just the Docs (DOC001)."""
    b = t.b
    b.go("/settings")
    version = b.js("text(document.getElementById('about-heading').parentElement.querySelector('p')).split(' ').pop()")
    # The address, the menu entries drawn as the current page (by the guide's inline
    # <style>, so this also shows that its policy lets the style work) and the heading.
    here = ("[location.pathname,"
            " all('#site-nav a.nav-list-link').filter((el) => +getComputedStyle(el).fontWeight >= 600).map(text).join('|'),"
            " text(document.querySelector('main h1'))]")
    footer = "text(document.querySelector('footer p'))"
    first = ["/doc/", "Bocka", "Bocka"]
    # The <style> of Just the Docs in every page, which the guide's policy allows.
    styled = "document.getElementById('jtd-nav-activation')?.sheet?.cssRules.length > 0"
    with t.step("Documentation for this version in About opens the first page of the guide, not the app"):
        b.js("void (window.__before = true)")
        b.click("the link", "button('Documentation for this version')")
        b.wait_equal("the address, the marked page and the heading", first, here)
        b.expect("it is a page of its own", "!window.__before && !document.querySelector('.home-layout')")
        b.wait_equal("the footer has the version of the settings", f"Documentation for Bocka version {version}", footer)
        b.expect("the theme's stylesheet is used",
                 "[...document.styleSheets].some((sheet) => sheet.href?.endsWith('/doc/assets/css/just-the-docs-default.css')"
                 " && sheet.cssRules.length > 100)")
    with t.step("the inline style of the first page is applied"):
        b.expect("the <style> of the page has rules", styled)
    with t.step("links in the menu open other pages, each with the version"):
        b.click("Installation", "button('Installation', document.getElementById('site-nav'))")
        b.wait_equal("the page", ["/doc/installation/", "Installation", "Installation"], here)
        b.wait_equal("the footer", f"Documentation for Bocka version {version}", footer)
        b.click("Tasks", "button('Tasks', document.getElementById('site-nav'))")
        b.wait_equal("the page", ["/doc/tasks.html", "Tasks", "Tasks"], here)
        b.wait_equal("the footer", f"Documentation for Bocka version {version}", footer)
        b.expect("the inline style of the page is applied", styled)
    with t.step("the search finds a word of the guide, and a result opens its page"):
        b.command("WebDriver:Navigate", {"url": b.base + "/doc/views.html"})
        b.wait("the views page", "location.pathname === '/doc/views.html'")
        # The search box reacts only once the search data is loaded.
        b.wait("the search data is loaded", "performance.getEntriesByType('resource')"
               ".some((entry) => entry.name.endsWith('/doc/assets/js/search-data.json') && entry.responseEnd > 0)")
        b.settle()
        b.type("the search box", "document.getElementById('search-input')", "Delay")
        result = "all('#search-results a.search-result').find((el) => text(el).includes('Delay'))"
        b.wait("a result with Delay", result)
        b.click("the result", result)
        b.wait("the tasks page at its heading",
               "location.pathname === '/doc/tasks.html' && location.hash.startsWith('#delay')")
        b.wait_equal("the heading", "Tasks", "text(document.querySelector('main h1'))")
    # Just the Docs 0.12.0 throws when the focus leaves its search box for nothing
    # (`updateSearchFocus` reads `relatedTarget.id`). Not the app's code: reported as a
    # known bug; any other error stays for the console check at the end.
    theirs = "TypeError: can't access property \"id\", nextFocusedElement is null"
    errors = b.page_errors()
    b.errors += [error for error in errors if theirs not in error]
    with t.step("the search of the guide leaves no error in the console",
                known_bug="Just the Docs 0.12.0: just-the-docs.js updateSearchFocus reads relatedTarget.id when the focus goes to nothing"):
        found = [error for error in errors if theirs in error]
        if found:
            raise CheckFailed(found[0])
    with t.step("a narrow window has the menu behind its button, and the page fits"):
        try:
            b.resize(500, 800)
            b.wait("the window is narrow", "innerWidth <= 500")
            b.expect("the page fits", "document.documentElement.scrollWidth <= innerWidth")
            nav = "seen(button('Settings', document.getElementById('site-nav')))"
            b.wait("the menu is hidden", f"!{nav}")
            b.click("the menu button", "document.getElementById('menu-button')")
            b.wait("the menu is shown", nav)
            b.click("Settings", "button('Settings', document.getElementById('site-nav'))")
            b.wait_equal("the page", "/doc/settings.html", "location.pathname")
            b.expect("the page fits", "document.documentElement.scrollWidth <= innerWidth")
        finally:
            b.resize(1200, 900)
    with t.step("Back to Bocka leads to the app"):
        b.click("Back to Bocka", "button('Back to Bocka')")
        b.wait_path("/")
        b.hydrated()
        b.wait("the pane", "paneLink('Today')")
    icon = "document.querySelector('.pane-footer .docs-icon')"
    with t.step("the book in the left pane opens the guide from the home page"):
        b.expect("templates, documentation, settings, side by side",
                 "((links) => links.map((el) => el.ariaLabel).join() === 'Templates,Documentation,Settings'"
                 " && links.every((el) => seen(el) && el.getBoundingClientRect().top === links[0].getBoundingClientRect().top))"
                 "(all('.pane-footer a'))")
        b.js("void (window.__before = true)")
        b.click("the book", icon)
        b.wait_equal("the address, the marked page and the heading", first, here)
        b.expect("it is a page of its own", "!window.__before && !document.querySelector('.home-layout')")
    with t.step("in a narrow window the book is in the menu"):
        try:
            b.resize(500, 800)
            b.go()
            b.wait("the window is narrow", "innerWidth <= 700")
            b.expect("the book is hidden", f"!seen({icon})")
            b.click("the hamburger", "document.getElementById('menu-button')")
            b.wait("the book is shown", f"seen({icon})")
            b.click("the book", icon)
            b.wait_equal("the address and the heading", ["/doc/", "Bocka"],
                         "[location.pathname, text(document.querySelector('main h1'))]")
        finally:
            b.resize(1200, 900)


def page_height(t):
    """Short pages are not higher or wider than the window (regression: 2rem to scroll)."""
    b = t.b
    # Early in the run, so the lists are short. The settings page is longer than
    # 900 px, so it is looked at in a window high enough for all of it.
    fits_high = "document.documentElement.scrollHeight <= innerHeight"
    fits_wide = "document.documentElement.scrollWidth <= innerWidth"
    try:
        for path in ("/", "/?view=all", "/templates", "/settings"):
            with t.step(f"{path} at desktop width can't be scrolled down"):
                b.resize(1200, 900)
                b.go(path)
                # A window higher than what is on the page (the settings are longer
                # than 900 px): then nothing may be left to scroll.
                # Parts of the settings come a moment later, so it is looked at until it stays.
                content, last = 0, -1
                while content != last:
                    b.settle()
                    time.sleep(0.2)
                    last, content = content, b.js("Math.ceil(document.querySelector('.home-layout > *:last-child')"
                                                  "?.getBoundingClientRect().bottom ?? 0)")
                if content > 700:
                    b.resize(1200, content + 300)
                b.wait("the window is wide", "innerWidth > 700")
                try:
                    b.wait("no vertical scroll", fits_high, timeout=2)
                except CheckFailed as error:
                    sizes = b.js("[document.documentElement.scrollHeight, innerHeight]")
                    raise CheckFailed(f"{error}: scrollHeight {sizes[0]}, window {sizes[1]}") from None
                b.expect("no horizontal scroll", fits_wide)
        b.resize(500, 800)
        for path in ("/", "/templates", "/settings"):
            with t.step(f"{path} in the narrow layout can't be scrolled sideways"):
                b.go(path)
                b.wait("the window is narrow", "innerWidth <= 700")
                b.wait("no horizontal scroll", fits_wide, timeout=2)
    finally:
        b.resize(1200, 900)


def password(t):
    """Changing the password with a wrong current one (AU007)."""
    b = t.b
    b.go("/settings")
    fields = ("current", "password", "repeat")
    def attempt(timeout=TIMEOUT):
        t.fill_password("current", password="not the password")
        t.fill_password("password", "repeat", password="a new password")
        t.refused("Current password is wrong.", *fields, timeout=timeout)

    with t.step("a wrong current password shows the error and empties all three fields"):
        attempt()
    with t.step("the same a second time in a row"):
        attempt(timeout=3)
    with t.step("the password is unchanged"):
        t.app.login(t.password)


def logout(t):
    """Logging out (AU003, APP004). Last: it ends the session."""
    b = t.b
    b.go("/settings")
    with t.step("Log out on all other devices ends a second session, not this one"):
        other = t.app.login(t.password)
        if not t.app.logged_in(other):
            raise CheckFailed("the second session did not work before")
        b.click("the button", "button('Log out on all other devices')")
        b.wait_equal("the notice", "Logged out on all other devices.", "text(document.querySelector('.notice-banner'))")
        if t.app.logged_in(other):
            raise CheckFailed("the second session still works")
        b.go("/settings")
    with t.step("Log out ends the session, also for a copy of its cookie"):
        token = b.command("WebDriver:GetCookies")
        token = next(cookie["value"] for cookie in token if cookie["name"] == "session")
        if not t.app.logged_in(token):
            raise CheckFailed("the copied cookie did not work before")
        b.click("the button", "button('Log out')")
        b.wait_path("/login.*")
        b.command("WebDriver:Navigate", {"url": t.app.base + "/"})
        b.wait_path("/login.*")
        if t.app.logged_in(token):
            raise CheckFailed("the copied cookie still works")


SCENARIOS = [page_height, create, check, repeat, calendar, edit, actions, timers, more_actions, description, tags, menu, delay, views, edit_view, event, any_length, template_subtasks, old_events, completed, pauses, rename_tag, delete_tag, subtasks, order, new_subtask, phase_moves, template_lines, offline, devices, leaving, thrown_out, other_data, mobile, theme, guide, password, logout]


# ---- without a server (--local) -----------------------------------------------

BANNER = "text(document.querySelector('.error-banner'))"
SERVER_ERROR = "Something went wrong. Try again."


def shell(t):
    """Opening it: no password, no server functions; settings without what needs a server."""
    b = t.b
    with t.step("the error collector sees an uncaught error and a console error"):
        sees_errors(b)
    with t.step("the first visit opens the home page, without a password"):
        b.go("/")
        b.wait_path("/")
        b.wait("the create field", "seen(document.getElementById('title'))")
    with t.step("the addresses of the password pages lead home too"):
        for path in ("/login", "/setup", "/password"):
            b.go(path)
            b.wait_path("/")
    with t.step("the settings have no password, notifications or logout, and say where the tasks are"):
        b.go("/settings")
        b.wait_equal("the headings", ["Where your tasks are", "Backup", "Restore", "Appearance",
                                      "Old events", "Completed tasks", "About"],
                     "all('.settings-page h2').filter(seen).map(text)")
        b.expect("no password field", "!document.querySelector('input[type=password]')")
        b.expect("nothing about logging out", "!button('Log out')")
        b.expect("the warning", "text(document.querySelector('.settings-page')).includes('Your tasks are only in this browser')")
    with t.step("the browser is asked to keep the data, and its answer is shown"):
        asked = "button('Ask the browser to keep them')"
        b.wait("an answer of the browser", f"{asked} || text(document.body).includes('delete them on its own')")
        # Firefox asks the user; the answer comes from the test.
        b.js("void (navigator.storage.persist = async () => false)")
        b.click("the button", asked)
        b.wait("the refusal", "text(document.body).includes('The browser did not agree. Download backups regularly.')")
        b.js("void (navigator.storage.persist = async () => true)")
        b.click("the button", asked)
        b.wait("the promise", f"text(document.body).includes(\"The browser won't delete them on its own\") && !{asked}")
        b.expect("the refusal is gone", "!text(document.body).includes('did not agree')")
    with t.step("nothing was asked from the server but files"):
        b.go()
        t.add_task("Asks nobody")
        t.open_task("Asks nobody")
        t.close_dialog()
        asked = b.js("performance.getEntriesByType('resource').map((entry) => new URL(entry.name))"
                     ".filter((url) => url.origin !== location.origin || !/^[/](pkg|icons)[/]|^[/][a-z-]+[.][a-z]+$/.test(url.pathname))"
                     ".map(String)")
        if asked:
            raise CheckFailed(f"requests to {asked}")


def stored(t):
    """The tasks are in IndexedDB, and nowhere else."""
    b = t.b
    with t.step("a task with a tag, a description and a date survives a reload and a new visit"):
        t.in_new_tag("keeping", "Kept in the browser")
        t.open_task("Kept in the browser")
        b.type("the description", "document.getElementById('detail-description')", "Zebra words")
        b.press(TAB)
        t.saved()
        t.close_dialog()
        for load in (b.reload, t.away):
            load()
            b.go()
            b.click("the tag", "paneTag('keeping')")
            b.wait_equal("the row", ["Kept in the browser"], "names(activeRows())")
        t.open_task("Kept in the browser")
        b.wait("the description", "text(dialog()).includes('Zebra words')")
        t.close_dialog()
    with t.step("the records have a format, and one record per task"):
        records = b.js(RECORDS)
        tasks = [json.loads(text) for key, text in records.items() if key.startswith("tasks ")]
        kept = [task for task in tasks if task["title"] == "Kept in the browser"]
        if records.get("format ") != "1" or len(kept) != 1 or kept[0]["description"] != "Zebra words":
            raise CheckFailed(f"format {records.get('format ')!r}, {len(kept)} records of the task")
    with t.step("no text of the owner is in the other places of the browser or was sent"):
        b.wait("the stored files", "caches.has('bocka-app-1')")
        places = b.js("""(async () => {
            const found = {cookies: document.cookie, local: JSON.stringify(localStorage),
                           session: JSON.stringify(sessionStorage), address: location.href};
            for (const name of await caches.keys()) {
                const cache = await caches.open(name);
                for (const request of await cache.keys()) {
                    const {pathname, search} = new URL(request.url);
                    // The code of the app is no text.
                    if (!pathname.endsWith('.wasm')) {
                        found[name + pathname + search] = await (await cache.match(request)).text();
                    }
                }
            }
            return found;
        })()""")
        log = t.app.log_path.read_text(errors="replace")
        for place, text in {**places, "the log of the server": log}.items():
            if any(word in text for word in ("Kept in", "Zebra", "keeping")):
                raise CheckFailed(f"text of a task in {place}")
        if places["bocka-app-1/"].count("<noscript>") != 1:
            raise CheckFailed("the stored page is not the empty one")


def tabs(t):
    """Two tabs at the same time."""
    b = t.b
    names = [f"Shared {number}" for number in range(6)]
    t.in_new_tag("sharing", *names)
    view = b.js("location.pathname + location.search")
    with t.second_tab(view) as switch:
        with t.step("a change shows in the other tab, on the home page and in its pane"):
            t.add_task("From the second #second-tab")
            switch()
            b.wait("the row in the first tab", "active('From the second')")
            b.wait("the tag in its pane", "paneTag('second-tab')")
        with t.step("changes at the same moment are all kept"):
            # Clicks made by JavaScript: input can only go to one tab at a time.
            click = "((names) => names.forEach((name) => boxOf(active(name)).click()))"
            switch()
            b.js(f"void (window.__start = new BroadcastChannel('start'), __start.onmessage = () => {click}(a))", names[1::2])
            switch()
            b.js(f"void ((new BroadcastChannel('start')).postMessage(1), {click}(a))", names[::2])
            for _ in range(2):
                b.wait_equal("the tasks that are left", ["From the second"], "names(activeRows())")
                switch()
            b.reload()
            b.wait_equal("the same after a reload", ["From the second"], "names(activeRows())")
        with t.step("a dialog that was opened before a change in the other tab doesn't undo it"):
            t.open_task("From the second")
            switch()
            t.open_task("From the second")
            t.replace_text("the title", "detail-title", "New title")
            b.press(TAB)
            t.saved()
            t.close_dialog()
            switch()
            b.type("the description", "document.getElementById('detail-description')", "New text")
            b.press(TAB)
            t.saved()
            t.close_dialog()
            b.reload()
            t.open_task("New title")
            b.wait("the description", "text(dialog()).includes('New text')")
            t.close_dialog()


def closed(t):
    """What happened while the app was closed: a timer and a reminder (TK013, TK006)."""
    b = t.b
    t.in_new_tag("closing", "Bread", "Later", "Pills")
    for title in ("Bread", "Later"):
        t.open_task(title)
        b.type("the minutes", "all('.detail-timer input', dialog())[1]", "5")
        b.click("Start", "button('Start', dialog())")
        t.saved()
        t.close_dialog()
    view = b.js("location.pathname + location.search")
    left = "text(active(a)?.querySelector('.task-timer-left'))"
    ended = "all('.timer-popup .reminder-title').filter(seen).map(text)"
    t.away()
    t.data.change("""(task, key) => {
        if (key[0] !== 'tasks') return;
        const day = (at) => [at.getFullYear(), at.getMonth() + 1, at.getDate()].map((n) => String(n).padStart(2, '0')).join('-');
        if (task.title === 'Bread') {
            task.timer.ends_at = (Date.now() - 1000) * 1000;
            task.timer_actions = [{kind: 'create_task', text: 'Eat it #closing', days: 0}];
        }
        if (task.title === 'Later') task.timer_actions = [{kind: 'create_task', text: 'Clean up #closing', days: 0}];
        // It is after noon for this browser (`TZ` in `Browser`).
        if (task.title === 'Pills') Object.assign(task, {due: day(new Date()), remind_at: '11:05'});
    }""")
    with t.step("a timer that ran out is ended at the next visit"):
        b.go(view)
        b.wait_equal("the popup", ["Time is up: Bread"], ended)
        b.expect("no time left in the row", f"!{left}", "Bread")
        b.wait("the other timer runs", left, "Later")
    with t.step("what its actions did is shown"):
        b.wait("the new task", "active('Eat it')", timeout=6)
    with t.step("its actions ran once"):
        b.reload()
        b.wait_equal("the popup after a reload", ["Time is up: Bread"], ended)
        b.expect("one new task", "names(activeRows()).filter((name) => name === 'Eat it').length === 1")
    with t.step("a reminder of earlier today is shown, and stays closed"):
        shown = "all('.reminder-popup:not(.timer-popup) .reminder-title').filter(seen).map(text)"
        b.wait_equal("the reminder", ["Pills"], shown)
        b.click("×", "document.querySelector('.reminder-popup:not(.timer-popup) [aria-label=\"Close reminder\"]')")
        b.wait_equal("no reminder", [], shown)
        b.reload()
        b.wait("the timer popup", f"{ended}.length")
        b.settle()
        b.expect("the reminder is still closed", f"!{shown}.length")
    with t.step("a timer that runs out while the app is open ends within seconds, and its action is shown"):
        t.data.end_timers(2)
        b.reload()
        b.wait_equal("the popup", ["Time is up: Bread", "Time is up: Later"], f"{ended}.sort()", timeout=15)
        b.wait("the new task", "active('Clean up')")
    b.click("×", "all('.timer-popup [aria-label=\"Close timer\"]')[0]")
    b.wait("one line", f"{ended}.length === 1")
    b.click("×", "all('.timer-popup [aria-label=\"Close timer\"]')[0]")


def failed_save(t):
    """A change that can't be saved is left out as a whole."""
    b = t.b
    t.in_new_tag("filling", "Before the failure")
    # The second record of a change can't be written: a full disk.
    b.js("""void (window.__put = IDBObjectStore.prototype.put, window.__count = 0,
        IDBObjectStore.prototype.put = function (...args) {
            if (++window.__count > 1) throw new DOMException('full', 'QuotaExceededError');
            return window.__put.apply(this, args);
        })""")
    before = t.records()
    with t.step("a task with a new tag that can't be saved gives an error, and nothing is stored"):
        b.type("the create field", "document.getElementById('title')", "Half a task #brand-new")
        b.wait("the tag list", "options('title-tag-list').length")
        b.press(ENTER)
        b.wait_equal("the error", SERVER_ERROR, BANNER)
        b.expect("a second record was refused", "window.__count > 1")
        if t.records() != before:
            raise CheckFailed("the records changed")
    with t.step("the typed text stays"):
        b.settle()
        b.expect("the text is in the field", "value('title') === 'Half a task #brand-new'")
    with t.step("once there is room again, it can be saved"):
        b.js("void (IDBObjectStore.prototype.put = window.__put)")
        t.replace_text("the create field", "title", "Half a task #brand-new")
        b.wait("the tag list", "options('title-tag-list').length")
        b.press(ENTER)
        b.wait("the row", "active('Half a task')")
        b.wait("the tag", "paneTag('brand-new')")


def newer_format(t):
    """Data of a newer version of the app is neither read nor changed."""
    b = t.b
    t.in_new_tag("versions", "From the future")
    t.away()
    t.data.put(["format", ""], "2")
    t.data.put(["newer_table", "x"], '{"unknown": true}')
    before = t.records()
    try:
        with t.step("the page says that something is wrong, and nothing is changed"):
            b.command("WebDriver:Navigate", {"url": b.base + "/?view=all"})
            b.wait_equal("the error", SERVER_ERROR, BANNER)
            b.expect("no task is shown", "!text(document.body).includes('From the future')")
            # The background work of the app has its turn too: every 5 seconds.
            time.sleep(5.5)
            if t.records() != before:
                raise CheckFailed("the records changed")
        with t.step("a backup and a restore are refused too"):
            b.command("WebDriver:Navigate", {"url": b.base + "/settings"})
            b.click("Download backup", "button('Download backup')")
            b.wait_equal("the error", SERVER_ERROR, "text(all('.settings-page [role=alert]').find((el) => seen(el) && text(el)))")
            t.restore(json.dumps({"format": "bocka-backup", "version": 1}))
            b.wait_path("/settings[?]error=server")
            if t.records() != before:
                raise CheckFailed("the records changed")
            if t.downloads():
                raise CheckFailed("a file was saved")
    finally:
        t.away()
        t.data.put(["format", ""], "1")
    with t.step("the version that knows it shows it again; a table it doesn't know stays"):
        b.go()
        b.wait("the task", "active('From the future')")
        t.add_task("Another one")
        if t.records().get("newer_table x") != before["newer_table x"]:
            raise CheckFailed("the unknown record is gone")


def backup(t):
    """Backup and restore in the browser, also between it and a server (APP001, APP002)."""
    b = t.b
    t.in_new_tag("saving", "In the backup")
    with t.step("Download backup saves a file with everything"):
        b.go("/settings")
        age = "text(document.getElementById('backup-heading').parentElement.querySelector('[role=status]'))"
        b.wait_equal("no backup yet", "You have no backup yet.", age)
        first = t.download()
        b.wait_equal("the age", "Your last backup is from today.", age)
        file = json.loads(first)
        shown = b.js(f"{RECORDS}.then((all) => Object.keys(all).filter((key) => key.startsWith('tasks ')).length)")
        titles = [task["title"] for task in file["tasks"]]
        if len(titles) != shown or "In the backup" not in titles:
            raise CheckFailed(f"{len(titles)} of {shown} tasks are in the file")
    b.go()
    t.add_task("Not in the backup")
    before = t.records()
    with t.step("refused files say why and change nothing"):
        wrong = json.loads(first)
        wrong["tasks"][-1]["title"] = "a\u0007b"
        for content, code, message in (
            ("not json", "backup_json", "The file is not a readable backup (it must be a JSON file)."),
            ("", "backup_json", "The file is not a readable backup (it must be a JSON file)."),
            ('{"format": "other", "version": 1}', "backup_format", "The file is not a Bocka backup."),
            (json.dumps(file | {"version": 2}), "backup_version",
             "The file comes from a newer version of the app, or has no version."),
            (json.dumps(wrong), "[a-z_]+", None),
            (first + " " * (8 * 1024 * 1024 + 1 - len(first.encode())), "backup_large", "The file is larger than 8 MiB."),
        ):
            t.restore(content)
            b.wait_path(f"/settings[?]error={code}")
            b.wait("the error", BANNER)
            if message:
                b.wait_equal("the error", message, BANNER)
            if t.records() != before:
                raise CheckFailed(f"the records changed after {code}")
    with t.step("a backup of exactly 8 MiB replaces everything with what is in it"):
        t.restore(first + " " * (8 * 1024 * 1024 - len(first.encode())))
        b.wait_path("/settings[?]notice=restored&.*")
        b.wait("the counts", "text(document.querySelector('.notice-banner')).startsWith('Backup restored: ')")
        b.go()
        b.wait("the task of the backup", "active('In the backup')")
        b.expect("the later task is gone", "!active('Not in the backup')")
        if same_backup(t.new_backup()) != same_backup(first):
            raise CheckFailed("the backup after the restore is another one")
    with t.other_server() as server:
        with t.step("a server restores the file, and its own backup has the same in it"):
            server.restore(first)
            if same_backup(server.backup()) != same_backup(first):
                raise CheckFailed("the backup of the server is another one")
        with t.step("a backup of the server is restored here, and is the same"):
            server.app.call("create_task", server.session, title="Made on the server #from-there",
                            due_date="2031-02-03", start_date="", view="all")
            theirs = server.backup()
            t.restore(theirs)
            b.wait_path("/settings[?]notice=restored&.*")
            b.go()
            b.wait("the task of the server", "active('Made on the server')")
            b.wait("its tag", "paneTag('from-there')")
            if same_backup(t.new_backup()) != same_backup(theirs):
                raise CheckFailed("the backup after the restore is another one")
    with t.step("an old completed task of a restored file stays for a day, so Never remove can be chosen (TK016)"):
        file = json.loads(first)
        file["tasks"].append(file["tasks"][0] | {"id": secrets_uuid(), "title": "Done long ago",
                                                 "completed_at": "2020-01-02T10:00:00Z"})
        t.restore(json.dumps(file))
        b.wait_path("/settings[?]notice=restored&.*")

        def after_cleanup():
            """The records after the background work of a new visit. Its first pass removes
            old completed tasks and, in the same transaction, waiting notifications."""
            t.away()
            t.data.put(["notifications", "x"], '{"title": "x", "body": "", "created_at": 1}')
            b.go()
            b.wait("the background work", f"{RECORDS}.then((all) => !all['notifications x'])")
            return "".join(t.records().values())

        if "Done long ago" not in after_cleanup():
            raise CheckFailed("the task was removed at once")
        # The same with the day over: so the pass above was one that removes.
        t.data.change("(record, key) => { if (key[0] === 'settings') record.cleanup_after = 1; }")
        if "Done long ago" in after_cleanup():
            raise CheckFailed("the task is still there after the wait")


def same_backup(text):
    """What must be equal in two backups of the same data."""
    file = json.loads(text)
    # When, by which version and where it was made.
    for name in ("exported_at", "app_version", "time_zone"):
        file.pop(name, None)
    for value in file.values():
        if isinstance(value, list):
            value.sort(key=lambda record: record["id"])
    return file


def hostile(t):
    """HTML in a restored file is shown as text (APP010-A2)."""
    b = t.b
    markup = '<img src=x onerror="window.__hit=1">'
    b.go()
    t.add_task("Plain #harmless")
    file = json.loads(t.new_backup())
    task = next(task for task in file["tasks"] if task["title"] == "Plain")
    task["title"] = f"{markup} title"
    task["description"] = f"{markup}\n\n<script>window.__hit=1</script>\n\n[link](javascript:window.__hit=1) end"
    task["due_date"] = "2031-01-02"
    tag = next(tag for tag in file["tags"] if tag["id"] in task["tags"])
    stamp = tag["created_at"]
    file["views"] = [{"id": secrets_uuid(), "name": f"{markup} view", "match_mode": "any",
                      "tags": [tag["id"]], "created_at": stamp}]
    file["events"] = [{"id": secrets_uuid(), "name": f"{markup} event", "tags": [tag["id"]],
                       "start_date": "2031-01-01", "end_date": "2031-01-05", "created_at": stamp}]
    with t.step("a tag can't have markup in its name: the file is refused"):
        name, tag["name"] = tag["name"], "<svg-onload=__hit=1>"
        t.restore(json.dumps(file))
        b.wait_path("/settings[?]error=tag_[a-z]+")
        tag["name"] = name
    with t.step("with markup in the names and texts it is restored"):
        t.restore(json.dumps(file))
        b.wait_path("/settings[?]notice=restored&.*")
    clean = "!window.__hit && !document.querySelector('img[src=x], [onerror], a[href^=\"javascript:\" i]')"
    with t.step("the rows and the pane show the markup as text"):
        b.go()
        b.wait("the row", "active(a)", task["title"])
        for name in (file["views"][0]["name"], file["events"][0]["name"]):
            b.wait(f"{name} in the pane", "paneEvent(a)", name)
        b.settle()
        b.expect("nothing of it is markup", clean)
    with t.step("so do the event, the view and the detail dialog"):
        for name in (file["views"][0]["name"], file["events"][0]["name"]):
            b.click(name, "paneEvent(a)", name)
            b.wait("the row", "active(a)", task["title"])
            b.expect("nothing of it is markup", clean)
        t.open_task(task["title"])
        b.wait("the description", "text(dialog()).includes('end')")
        b.settle()
        b.expect("nothing of it is markup", clean)
        t.close_dialog()


def secrets_uuid():
    """A new random UUID (version 4)."""
    raw = secrets.token_hex(16)
    return f"{raw[:8]}-{raw[8:12]}-4{raw[13:16]}-a{raw[17:20]}-{raw[20:]}"


def notice(t):
    """The notice about backups on the home page."""
    b = t.b
    banner = "document.querySelector('.backup-notice')"
    start = "Your tasks are only in this browser. If its data is cleared, they are gone. "
    day = 24 * 60 * 60

    def visit(backup_days=None, closed_days=None):
        """Opens the home page as if these things were done so many days ago. A minute more,
        so the seconds of the test don't matter."""
        for name, days in (("last_backup", backup_days), ("backup_notice_closed", closed_days)):
            if days is None:
                b.js("void localStorage.removeItem(a)", name)
            else:
                b.js("void localStorage.setItem(a, String(Math.floor(Date.now() / 1000) - b))", name, int(days * day) + 60)
        b.go()

    def shows(sentence):
        b.wait_equal("the notice", start + sentence, f"text({banner}?.querySelector('span'))")

    b.go()
    with t.step("without a backup it is there, until it is closed; it comes back after 30 days"):
        visit()
        shows("You have no backup yet.")
        b.click("×", f"{banner}.querySelector('[aria-label=\"Close backup notice\"]')")
        b.wait("it is gone", f"!{banner}")
        b.reload()
        b.expect("it is still gone", f"!{banner}")
        visit(closed_days=29.9)
        b.expect("not yet", f"!{banner}")
        visit(closed_days=30)
        shows("You have no backup yet.")
    with t.step("a backup also closes it for 30 days; then it says how old that is"):
        t.data.forget_downloads()
        b.click("Download backup", "button('Download backup')")
        b.wait("it is gone", f"!{banner}")
        t.data.wait_download()
        b.reload()
        b.expect("it is still gone", f"!{banner}")
        visit(backup_days=29.9)
        b.expect("not yet", f"!{banner}")
        visit(backup_days=30)
        shows("Your last backup is 30 days old.")
        visit(backup_days=100, closed_days=29)
        b.expect("closed later than the backup", f"!{banner}")
        visit(backup_days=100, closed_days=31)
        shows("Your last backup is 100 days old.")
    with t.step("the settings say the age in words"):
        age = "text(document.getElementById('backup-heading').parentElement.querySelector('[role=status]'))"
        for days, sentence in ((0, "is from today"), (0.9, "is from today"), (1, "is 1 day old"), (2, "is 2 days old")):
            visit(backup_days=days)
            b.go("/settings")
            b.wait_equal(f"after {days} days", f"Your last backup {sentence}.", age)


def no_connection(t):
    """The app opens and works while the server is away; later it is brought up to date."""
    b = t.b
    t.in_new_tag("flying", "Written before")
    view = b.js("location.pathname + location.search")
    with t.step("the worker runs and has stored the files of the app"):
        b.wait("the worker controls the page", "navigator.serviceWorker.controller?.scriptURL === location.origin + '/sw-local.js'")
        files = "caches.open('bocka-app-1').then((cache) => cache.keys()).then((keys) => keys.map((key) => new URL(key.url).pathname))"
        b.wait("the code is stored", f"{files}.then((all) => all.some((path) => path.endsWith('.wasm')))")
        others = [path for path in b.js(files) if not path.startswith("/pkg/")]
        expected = ["/", "/fonts/familjen-grotesk-latin-ext.woff2", "/fonts/familjen-grotesk-latin.woff2", "/icons/apple-touch-icon.png", "/icons/icon.svg", "/manifest.webmanifest", "/offline.css", "/offline.html"]
        if sorted(others) != expected:
            raise CheckFailed(f"stored are {others}")
    with t.app.stopped():
        with t.step("without the server the app opens on every page, with its style"):
            for path, wanted in ((view, "active('Written before')"), ("/", "document.getElementById('title')"),
                                 ("/templates", "button('Settings') || text(document.body).includes('Templates')"),
                                 ("/settings", "document.getElementById('restore-file')")):
                b.go(path)
                b.wait(f"the content of {path}", wanted)
                b.wait("the stylesheet is used", "[...document.styleSheets].some((sheet) => sheet.cssRules.length > 100)")
        with t.step("tasks are created and checked, and are there after a reload"):
            b.go(view)
            t.add_task("Written on the way")
            b.click("the checkbox", "boxOf(active('Written before'))")
            b.wait("it is done", "done('Written before')")
            t.reload_page()
            b.wait_equal("the tasks", [["Written on the way"], ["Written before"]], "[names(activeRows()), names(doneRows())]")
        with t.step("a backup can be made"):
            if "Written on the way" not in t.new_backup():
                raise CheckFailed("the task is not in it")
        with t.step("the guide needs the server, and says so"):
            b.command("WebDriver:Navigate", {"url": b.base + "/doc/"})
            b.wait_equal("the heading", "You are offline", "text(document.querySelector('h1'))")
        b.go(view)
    with t.step("with the server back, the tasks are the same and a new version of a file is used and stored"):
        style = t.app.site / "pkg" / "bocka.css"
        style.write_text(style.read_text() + "\n.new-version-of-the-app{color:red}\n")
        t.reload_page()
        b.wait_equal("the tasks", ["Written on the way"], "names(activeRows())")
        b.wait("the new style is used", "[...document.styleSheets].some((sheet) => [...sheet.cssRules].some((rule) => rule.selectorText === '.new-version-of-the-app'))")
        b.wait("it is stored", "caches.match('/pkg/bocka.css').then((file) => file.text()).then((text) => text.includes('new-version-of-the-app'))")


def days(t):
    """The days and moments of the browser's time zone, compared with those of the server."""
    b = t.b
    b.go()
    # The function of src/device/calendar.rs, and the table that the server's own is tested with.
    code = next(path for path in (t.app.site / "pkg" / "snippets").rglob("*.js") if "local_moment" in path.read_text())
    code = f"/{code.relative_to(t.app.site)}"
    table = (ROOT / "src/tasks/book/tests/zones.rs").read_text()
    table = re.findall(r'"([A-Z][A-Za-z_/]+)",\s*"(\d{4}-\d\d-\d\d \d\d:\d\d)",\s*"(\d{4}-\d\d-\d\d \d\d:\d\d)"', table)
    zones = {}
    for zone, local, expected in table:
        zones.setdefault(zone, []).append((local, expected))
    try:
        with t.step("a time that the clocks skip is moved on, and of one that comes twice the second counts"):
            if len(table) < 30 or len(zones) < 8:
                raise CheckFailed(f"only {len(table)} rows for {len(zones)} zones found in zones.rs")
            for zone, rows in zones.items():
                b.set_zone(zone)
                parts = [[int(part) for part in re.split("[- :]", local)] for local, _ in rows]
                found = b.js("""import(a).then((code) => b.map((parts) =>
                    new Date(code.local_moment(...parts)).toISOString().slice(0, 16).replace('T', ' ')))""", code, parts)
                wrong = [(local, expected, got) for (local, expected), got in zip(rows, found) if got != expected]
                if wrong:
                    raise CheckFailed(f"{zone}: (local time, expected, found) {wrong}")
        with t.step("today is the day of the browser, on both sides of the date line"):
            seen = set()
            for zone, hours in (("Pacific/Kiritimati", 14), ("Pacific/Pago_Pago", -11)):
                b.set_zone(zone)
                b.reload()
                today = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(hours=hours)).date().isoformat()
                b.click("the calendar button", "document.getElementById('date-popover-button')")
                b.click("the due date field", "document.getElementById('due_date_button')")
                b.wait_equal(f"today in {zone}", today, "document.querySelector('.calendar-day.today')?.ariaLabel")
                seen.add(today)
            if len(seen) != 2:
                raise CheckFailed("the two zones have the same day")
    finally:
        b.set_zone("")


# The ordinary scenarios that also run without a server. Left out are those that ask the
# server something themselves (`login` and `call`), that hold back or break its answers
# (calendar, description), and what only a server has (offline, guide, password, logout).
LOCAL_SCENARIOS = [
    # `page_height` before there is much in the settings.
    page_height, shell, stored, tabs, closed, failed_save, newer_format, backup, hostile, notice, no_connection,
    days, create, check, repeat, edit, tags, menu, delay, views, event, completed, rename_tag, subtasks, order,
    new_subtask, mobile, theme,
]


# ---- main ---------------------------------------------------------------------


def arguments():
    parser = argparse.ArgumentParser(
        description="Browser regression test of the built app (see the top of this file)."
    )
    parser.add_argument("--build", action="store_true", help="run `scripts/docs.sh` and `cargo leptos build` first")
    parser.add_argument("--local", action="store_true", help="test the app without a server's data")
    parser.add_argument("--only", default="", metavar="NAMES", help="scenarios to run, separated by commas")
    parser.add_argument("--list", action="store_true", help="list the scenarios and exit")
    options = parser.parse_args()
    scenarios = LOCAL_SCENARIOS if options.local else SCENARIOS
    if options.list:
        for scenario in scenarios:
            print(f"{scenario.__name__:<17} {scenario.__doc__.splitlines()[0]}")
        sys.exit(0)
    wanted = [name for name in options.only.split(",") if name]
    unknown = set(wanted) - {scenario.__name__ for scenario in scenarios}
    if unknown:
        parser.error(f"unknown scenario: {', '.join(sorted(unknown))} (see --list)")
    options.scenarios = [s for s in scenarios if not wanted or s.__name__ in wanted]
    return options


def test(options, undo):
    """Starts everything and runs the scenarios. Each started thing first puts its
    clean-up on `undo`."""
    if options.build:
        # The guide first: `cargo leptos build` copies public/doc into target/site.
        if subprocess.run([ROOT / "scripts" / "docs.sh"], cwd=ROOT).returncode != 0:
            raise CannotRun("`scripts/docs.sh` failed")
        if subprocess.run(["cargo", "leptos", "build"], cwd=ROOT).returncode != 0:
            raise CannotRun("`cargo leptos build` failed")
    if not shutil.which("firefox"):
        raise CannotRun("firefox is not installed")
    tool = build_data_tool()
    binary, site = newest_build()
    print(f"testing {binary.relative_to(ROOT)}")
    started = time.monotonic()
    # Not in /tmp, which is often in memory: a debug build alone is 400 MB.
    work = pathlib.Path(tempfile.mkdtemp(prefix="bocka-browser-test-", dir=ROOT / "target"))
    undo.append(lambda: shutil.rmtree(work, ignore_errors=True))
    data = LocalData(work) if options.local else Data(work, tool)
    app = App(work, binary, site, None if options.local else data)
    undo.append(app.stop)
    browser = Browser(work, app)
    undo.append(lambda: stop_group(browser.process))
    app.wait_ready()
    browser.connect()

    if options.local:
        t = LocalRun(app, browser, data, (binary, site, tool), undo)
    else:
        t = Run(app, browser, data, undo)
    if options.local or t.run("setup", setup):
        for scenario in options.scenarios:
            t.run(scenario.__name__, scenario)
    else:
        print("          nothing else can be tested without a login")
    t.scenario = "server"
    panics = [line for line in app.log_path.read_text(errors="replace").splitlines() if "panicked" in line]
    if panics or not app.process or app.process.poll() is not None:
        t.fail("the server ran without a panic", " | ".join(panics[:3]) or "it stopped")
    print(
        f"{t.passed} passed, {t.failures} failed, {t.known} known bug(s), "
        f"{browser.compile_faults} compile fault(s) "
        f"in {time.monotonic() - started:.0f} s"
    )
    return 1 if t.failures else 0


def stop(signum, _frame):
    """Ctrl-C, SIGTERM and SIGHUP end the run, with the clean-up."""
    raise KeyboardInterrupt


def main():
    options = arguments()
    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, stop)
    undo = []
    try:
        code = test(options, undo)
    except (CannotRun, OSError) as error:
        print(f"error: {error}", file=sys.stderr)
        code = 2
    except KeyboardInterrupt:
        print("stopped; cleaning up", file=sys.stderr)
        code = 130
    finally:
        # A second Ctrl-C must not leave anything behind.
        for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            signal.signal(sig, signal.SIG_IGN)
        for action in reversed(undo):
            try:
                action()
            except Exception as error:  # the other clean-ups must still run
                print(f"WARNING: clean-up: {error}", file=sys.stderr)
    sys.exit(code)


if __name__ == "__main__":
    main()
