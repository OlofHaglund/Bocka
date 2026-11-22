#!/usr/bin/env bash
# Static checks of the release workflow (PB001 "Validation checks (tests)",
# "Workflow (static check)"; design/release.md).
#
# Usage:
#   scripts/check-workflow.sh [--no-actionlint] [--no-tag-tests] [WORKFLOW]
#
#   WORKFLOW          default .github/workflows/container-image.yml
#   --no-actionlint   skip actionlint (it is SKIPped anyway when neither the
#                     binary nor podman/docker with its image is available)
#   --no-tag-tests    do not run scripts/test-image-tags.sh at the end
#
# Every check prints PASS, FAIL or SKIP with the PB001 abuse-case ID (A1-A8).
# The exit status is 1 if any check FAILed (SKIPs do not fail).
#
# YAML is parsed, not grepped: with PyYAML when `python3 -c 'import yaml'`
# works (duplicate keys are refused, so a second `on:` cannot hide), otherwise
# through yq (installed, or the docker.io/mikefarah/yq image via podman or
# docker) converted to JSON; the checks themselves always run in python3
# (standard library only). Only the "# vX" comments after `uses:` are checked
# on the raw text, because YAML drops comments.
#
# CHECK_WORKFLOW_YQ=1 forces the yq path (to test the fallback).
#
# actionlint runs from PATH, else as docker.io/rhysd/actionlint:latest through
# podman or docker.
#
# Needs: bash, python3. Optional: PyYAML or yq or podman/docker, actionlint.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT" || exit 2

WORKFLOW=".github/workflows/container-image.yml"
DEPENDABOT=".github/dependabot.yml"
RUN_ACTIONLINT=1
RUN_TAG_TESTS=1
while [ $# -gt 0 ]; do
  case "$1" in
    --no-actionlint) RUN_ACTIONLINT=0 ;;
    --no-tag-tests) RUN_TAG_TESTS=0 ;;
    -h|--help) sed -n '2,26p' "$0"; exit 0 ;;
    -*) echo "unknown option: $1" >&2; exit 2 ;;
    *) WORKFLOW="$1" ;;
  esac
  shift
done

FAILS=0
pass() { printf 'PASS  %-9s %s\n' "$1" "$2"; }
fail() { printf 'FAIL  %-9s %s\n' "$1" "$2"; FAILS=$((FAILS + 1)); }
skip() { printf 'SKIP  %-9s %s\n' "$1" "$2"; }

command -v python3 >/dev/null || { echo "python3 is required" >&2; exit 2; }
[ -f "$WORKFLOW" ] || { echo "no workflow file $WORKFLOW" >&2; exit 2; }

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# container_engine: prints podman or docker, whichever works, or nothing.
container_engine() {
  if command -v podman >/dev/null 2>&1; then echo podman
  elif command -v docker >/dev/null 2>&1; then echo docker; fi
}

# to_json FILE OUT: converts YAML FILE to JSON in OUT with yq; prints the method.
to_json() {
  local file="$1" out="$2" engine
  if command -v yq >/dev/null 2>&1 && yq -o json '.' "$file" >"$out" 2>/dev/null; then
    echo "yq"; return 0
  fi
  engine="$(container_engine)"
  if [ -n "$engine" ] && "$engine" run --rm -i docker.io/mikefarah/yq -o json '.' <"$file" >"$out" 2>/dev/null; then
    echo "yq ($engine image)"; return 0
  fi
  return 1
}

# Choose the YAML loader.
if [ "${CHECK_WORKFLOW_YQ:-0}" != 1 ] && python3 -I -c 'import yaml' >/dev/null 2>&1; then
  LOADER=pyyaml
  echo "YAML parser: PyYAML"
else
  if m1="$(to_json "$WORKFLOW" "$WORK/workflow.json")" && to_json "$DEPENDABOT" "$WORK/dependabot.json" >/dev/null; then
    LOADER=json
    echo "YAML parser: $m1"
  else
    fail PB001     "no YAML parser (PyYAML, yq or its image); workflow checks not run"
    LOADER=""
  fi
fi

if [ -n "$LOADER" ]; then
  # The checks print PASS/FAIL/SKIP lines; FAIL lines are counted below.
  python3 -I - "$LOADER" "$WORKFLOW" "$DEPENDABOT" "$WORK/workflow.json" "$WORK/dependabot.json" \
    >"$WORK/py.out" 2>&1 <<'PY'
import json
import re
import sys

loader, wf_path, db_path, wf_json, db_json = sys.argv[1:6]


def out(status, ident, msg):
    print(f"{status:<5} {ident:<9} {msg}")


def ok(ident, msg):
    out("PASS", ident, msg)


def bad(ident, msg):
    out("FAIL", ident, msg)


def check(cond, ident, msg, why=""):
    if cond:
        ok(ident, msg)
    else:
        bad(ident, msg + (f"  [{why}]" if why else ""))


def load(path, json_path):
    if loader == "pyyaml":
        import yaml

        class UniqueLoader(yaml.SafeLoader):
            pass

        def mapping(loader_, node, deep=False):
            seen = set()
            for key_node, _ in node.value:
                key = loader_.construct_object(key_node, deep=deep)
                if key in seen:
                    raise ValueError(f"duplicate key {key!r} at line {key_node.start_mark.line + 1}")
                seen.add(key)
            return loader_.construct_mapping(node, deep)

        UniqueLoader.add_constructor(yaml.resolver.BaseResolver.DEFAULT_MAPPING_TAG, mapping)
        with open(path, encoding="utf-8") as f:
            return yaml.load(f, Loader=UniqueLoader)
    with open(json_path, encoding="utf-8") as f:
        return json.load(f)


try:
    wf = load(wf_path, wf_json)
except Exception as e:  # noqa: BLE001
    bad("PB001", f"workflow does not parse: {e}")
    sys.exit(0)
check(isinstance(wf, dict), "PB001", "workflow parses to a mapping (no duplicate keys)")
if not isinstance(wf, dict):
    sys.exit(0)

with open(wf_path, encoding="utf-8") as f:
    raw = f.read()

# YAML 1.1 (PyYAML) reads the key `on` as True.
on = wf.get("on", wf.get(True))
jobs = wf.get("jobs") or {}
if not isinstance(jobs, dict):
    jobs = {}


def steps_of(job):
    s = job.get("steps") if isinstance(job, dict) else None
    return s if isinstance(s, list) else []


def run_of(step):
    r = step.get("run") if isinstance(step, dict) else None
    return r if isinstance(r, str) else ""


def label(step, i):
    return step.get("name") or step.get("uses") or f"step {i + 1}"


def as_text(v):
    return json.dumps(v) if not isinstance(v, str) else v


def code_lines(script):
    """Lines of a shell script without comments (rough: drops `#` to the end of
    a line when it starts a word)."""
    for line in script.splitlines():
        line = re.sub(r"(^|\s)#.*$", "", line)
        if line.strip():
            yield line


# Matched per code line (comments dropped), so prose in a comment never counts.
PUSH_RE = re.compile(r"\b(podman|docker|buildah)[ \t]+(\S+[ \t]+)*?push\b|\bskopeo[ \t]+copy\b")
LOGIN_RE = re.compile(r"\b(podman|docker|buildah|skopeo|helm|oras)[ \t]+(\S+[ \t]+)*?login\b")
BUILD_RE = re.compile(r"\b(podman|docker|buildah)[ \t]+(build|buildx[ \t]+build|bud)\b")


def any_line(rx, script):
    return any(rx.search(l) for l in code_lines(script))
LOGIN_ACTIONS = ("docker/login-action", "redhat-actions/podman-login")
PUSH_ACTIONS = ("docker/build-push-action", "redhat-actions/push-to-registry")


def is_push(step):
    uses = step.get("uses") or ""
    return any_line(PUSH_RE, run_of(step)) or uses.split("@")[0] in PUSH_ACTIONS


def is_login(step):
    uses = step.get("uses") or ""
    return any_line(LOGIN_RE, run_of(step)) or uses.split("@")[0] in LOGIN_ACTIONS


def is_smoke(step):
    return "scripts/smoke-deploy.sh" in run_of(step)


def is_build(step):
    return any_line(BUILD_RE, run_of(step))


# ---------------------------------------------------------------- A2 triggers
events = on if isinstance(on, dict) else ({on: None} if isinstance(on, str) else {e: None for e in on or []})
check(set(events) == {"push"}, "PB001-A2", "the only trigger is `push`",
      f"triggers: {sorted(map(str, events))}")
for forbidden in ("pull_request_target", "workflow_run", "pull_request", "workflow_dispatch",
                  "repository_dispatch", "issue_comment", "schedule"):
    check(forbidden not in events, "PB001-A2", f"no `{forbidden}` trigger")
push = events.get("push") if isinstance(events.get("push"), dict) else {}
check(push.get("branches") == ["main"], "PB001-A2", "push branches are exactly [main]",
      f"branches: {push.get('branches')!r}")
check(push.get("tags") == ["v*"], "PB001-A2", "push tags are exactly [\"v*\"]",
      f"tags: {push.get('tags')!r}")
check(set(push) <= {"branches", "tags"}, "PB001-A2",
      "push filter has no other keys (branches-ignore, tags-ignore, paths ...)",
      f"keys: {sorted(push)}")
check(raw.count("pull_request_target") == 0 and "workflow_run" not in raw, "PB001-A2",
      "the text never mentions pull_request_target or workflow_run")

# --------------------------------------------------------------- A1 pinning
SHA_RE = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+(/[^@\s]+)?@[0-9a-f]{40}$")
TRUSTED_OWNERS = {"actions", "docker", "redhat-actions"}
all_uses = []
for jname, job in jobs.items():
    if isinstance(job, dict) and job.get("uses"):
        all_uses.append((f"job {jname}", job["uses"]))
    for i, step in enumerate(steps_of(job)):
        if isinstance(step, dict) and "uses" in step:
            all_uses.append((f"{jname}: {label(step, i)}", step["uses"]))
check(bool(all_uses), "PB001-A1", f"workflow uses {len(all_uses)} action(s)")
for where, uses in all_uses:
    uses_s = str(uses)
    check(bool(SHA_RE.match(uses_s)), "PB001-A1", f"`{uses_s}` is pinned to a 40-hex commit SHA ({where})")
    owner = uses_s.split("/")[0]
    check(owner in TRUSTED_OWNERS, "PB001-A1",
          f"`{owner}/...` is a well-known action owner ({', '.join(sorted(TRUSTED_OWNERS))})")
uses_lines = [l for l in raw.splitlines() if re.match(r"^\s*(-\s+)?uses:", l)]
check(len(uses_lines) == len(all_uses), "PB001-A1",
      "every `uses:` line in the text is a parsed action (none hidden in a string)",
      f"{len(uses_lines)} lines vs {len(all_uses)} parsed")
for l in uses_lines:
    check(bool(re.search(r"@[0-9a-f]{40}\s+#\s*v\d+(\.\d+)*\S*\s*$", l)), "PB001-A1",
          f"`uses:` line has a `# vX.Y.Z` version comment: {l.strip()}")

# ----------------------------------------------------------- A3 permissions
check(wf.get("permissions") == {"contents": "read"}, "PB001-A3",
      "top-level permissions are exactly `contents: read`", f"got {wf.get('permissions')!r}")
publish_jobs = [j for j, job in jobs.items() if any(is_push(s) for s in steps_of(job))]
check(len(publish_jobs) == 1, "PB001-A4", "exactly one job pushes images",
      f"pushing jobs: {publish_jobs}")
publish = publish_jobs[0] if publish_jobs else None
for jname, job in jobs.items():
    perms = job.get("permissions") if isinstance(job, dict) else None
    check(perms not in ("write-all", "read-all") , "PB001-A3", f"job {jname}: permissions are not write-all/read-all")
    writes = sorted(k for k, v in perms.items() if v == "write") if isinstance(perms, dict) else []
    if jname == publish:
        expected = {"contents": "read", "packages": "write", "id-token": "write", "attestations": "write"}
        check(perms == expected, "PB001-A3",
              f"publish job {jname}: permissions are exactly {expected}", f"got {perms!r}")
    else:
        check(not writes, "PB001-A3", f"job {jname} (not publishing) has no write permission",
              f"writes: {writes}")
check("write-all" not in raw, "PB001-A3", "the text never says write-all")

# ------------------------------------------------- A8 no expressions in run
for jname, job in jobs.items():
    for i, step in enumerate(steps_of(job)):
        r = run_of(step)
        if r:
            check("${{" not in r, "PB001-A8", f"{jname}: `{label(step, i)}` run script has no `${{{{ }}}}`")
    defaults = (job.get("defaults") or {}) if isinstance(job, dict) else {}
    check("${{" not in as_text(defaults), "PB001-A8", f"job {jname}: no expression in defaults")
check("${{" not in as_text(wf.get("defaults") or {}), "PB001-A8", "no expression in top-level defaults")
# Untrusted event fields must not appear anywhere but env:/with:/settings, and
# the commit message, PR title or head ref not at all.
for risky in ("github.event.head_commit.message", "github.event.pull_request.title",
              "github.event.pull_request.body", "github.head_ref", "github.event.commits"):
    check(risky not in raw, "PB001-A8", f"workflow never reads `{risky}`")

# -------------------------------------------------- A4 smoke test before push
for jname, job in jobs.items():
    steps = steps_of(job)
    pushes = [i for i, s in enumerate(steps) if is_push(s)]
    logins = [i for i, s in enumerate(steps) if is_login(s)]
    if not pushes and not logins:
        continue
    smokes = [i for i, s in enumerate(steps) if is_smoke(s)]
    builds = [i for i, s in enumerate(steps) if is_build(s)]
    check(bool(smokes), "PB001-A4", f"job {jname}: has a smoke-deploy.sh step")
    check(len(builds) == 1, "PB001-A4", f"job {jname}: builds the image exactly once",
          f"build steps: {builds}")
    if not smokes or not builds:
        continue
    smoke_i = smokes[0]
    smoke = steps[smoke_i]
    first_secret = min(pushes + logins)
    check(builds[0] < smoke_i, "PB001-A4", f"job {jname}: build comes before the smoke test")
    check(smoke_i < first_secret, "PB001-A4",
          f"job {jname}: smoke test (step {smoke_i + 1}) comes before every login/push step "
          f"(first at step {first_secret + 1})")
    check(builds[0] < min(logins) if logins else True, "PB001-A6",
          f"job {jname}: the build runs before any registry login (no secret during the build)")
    check("--skip-build" in run_of(smoke), "PB001-A4",
          "smoke test uses --skip-build (tests the built image, does not rebuild)")
    check(not smoke.get("continue-on-error") and "if" not in smoke, "PB001-A4",
          "smoke step has no continue-on-error and no `if:`")
    for i in pushes + logins:
        cond = str(steps[i].get("if", ""))
        check(not re.search(r"always|failure|cancelled", cond) and not steps[i].get("continue-on-error"),
              "PB001-A4", f"`{label(steps[i], i)}` only runs after earlier steps succeeded",
              f"if: {cond!r}")
    for i in range(smoke_i + 1, first_secret):
        check("continue-on-error" not in steps[i], "PB001-A4",
              f"`{label(steps[i], i)}` between smoke and push has no continue-on-error")
    # Same image variable in build, smoke test and push.
    m_img = re.search(r"--image[ =]+\"?\$\{?([A-Za-z_][A-Za-z0-9_]*)", run_of(smoke))
    m_bld = re.search(r"(?:-t|--tag)[ =]+\"?\$\{?([A-Za-z_][A-Za-z0-9_]*)", run_of(steps[builds[0]]))
    var = m_img.group(1) if m_img else None
    check(var is not None, "PB001-A4", "smoke test names the image with --image \"$VAR\"")
    check(m_bld is not None and m_bld.group(1) == var, "PB001-A4",
          f"build tags the image with the same variable (${var})",
          f"build: {m_bld.group(1) if m_bld else None}")
    for i in pushes:
        r = run_of(steps[i])
        pl = [l for l in code_lines(r) if PUSH_RE.search(l)]
        check(bool(pl) and all(re.search(r"\$\{?" + re.escape(var or "-") + r"\b", l) for l in pl),
              "PB001-A4", f"`{label(steps[i], i)}`: every push line pushes ${var}", f"{pl}")
    jenv = job.get("env") or {}
    check(var in jenv or var in (wf.get("env") or {}), "PB001-A4",
          f"${var} is set once in the job or workflow env")
    reassigned = [label(s, i) for i, s in enumerate(steps)
                  if re.search(r"\b" + re.escape(var or "-") + r"=", run_of(s))
                  or (var in (s.get("env") or {}))]
    check(not reassigned, "PB001-A4", f"no step re-defines ${var} (GITHUB_ENV or step env)",
          f"{reassigned}")

# ------------------------------------------------------------ A5 tag logic
tag_steps = [(j, i, s) for j, job in jobs.items() for i, s in enumerate(steps_of(job))
             if "scripts/image-tags.sh" in run_of(s)]
check(len(tag_steps) == 1, "PB001-A5", "exactly one step computes tags with scripts/image-tags.sh")
if tag_steps:
    tj, ti, ts = tag_steps[0]
    check(bool(re.search(r'scripts/image-tags\.sh\s+"\$GITHUB_REF"\s+"\$GITHUB_SHA"', run_of(ts))),
          "PB001-A5", "image-tags.sh gets \"$GITHUB_REF\" \"$GITHUB_SHA\" (quoted)")
    check(bool(ts.get("id")), "PB001-A5", "the tag step has an id")
    if publish == tj:
        check(ti < min([i for i, s in enumerate(steps_of(jobs[tj])) if is_build(s)] or [ti + 1]),
              "PB001-A5", "tags are computed (and the ref checked) before the build")
        for i, s in enumerate(steps_of(jobs[tj])):
            if is_push(s):
                envtxt = as_text(s.get("env") or {})
                check(f"steps.{ts.get('id')}.outputs" in envtxt, "PB001-A5",
                      f"`{label(s, i)}` takes its tags from the image-tags.sh step output")
for jname, job in jobs.items():
    for i, step in enumerate(steps_of(job)):
        lines = [l for l in code_lines(run_of(step)) if re.search(r"\blatest\b", l)]
        check(not lines, "PB001-A5", f"{jname}: `{label(step, i)}` script has no literal `latest`",
              f"{lines}")
        check(not re.search(r"\blatest\b", as_text(step.get("with") or {})) and
              not re.search(r"\blatest\b", as_text(step.get("env") or {})),
              "PB001-A5", f"{jname}: `{label(step, i)}` with:/env: have no literal `latest`")
check("metadata-action" not in raw, "PB001-A5",
      "no docker/metadata-action (tag logic only in image-tags.sh)")

# ---------------------------------------------------------- A5 concurrency
for jname in [publish] if publish else []:
    job = jobs[jname]
    conc = job.get("concurrency") or wf.get("concurrency")
    group = conc.get("group") if isinstance(conc, dict) else conc
    check(isinstance(conc, dict) and conc.get("cancel-in-progress") is False, "PB001-A5",
          f"job {jname}: concurrency with cancel-in-progress: false", f"got {conc!r}")
    check(isinstance(group, str) and "github.ref" in group, "PB001-A5",
          f"job {jname}: concurrency group is per ref", f"group {group!r}")

# ------------------------------------------- A2/A3 environment and secrets
if publish:
    job = jobs[publish]
    envn = job.get("environment")
    envn = envn.get("name") if isinstance(envn, dict) else envn
    check(envn == "release", "PB001-A2", f"publish job {publish} uses `environment: release`",
          f"got {envn!r}")
    check(job.get("timeout-minutes") is not None, "PB001-A4", f"publish job {publish} has timeout-minutes")
for jname, job in jobs.items():
    ro = job.get("runs-on") if isinstance(job, dict) else None
    check("self-hosted" not in as_text(ro), "PB001-A2", f"job {jname} runs on a GitHub-hosted runner ({ro})")

SECRET_REF = re.compile(r"secrets\.([A-Za-z_][A-Za-z0-9_]*)(\s*(!=|==)\s*'')?")
check("secrets." not in as_text(wf.get("env") or {}), "PB001-A3", "no secret in the top-level env")
for jname, job in jobs.items():
    check("secrets." not in as_text(job.get("env") or {}), "PB001-A3", f"job {jname}: no secret in the job env")
    check("secrets: inherit" not in as_text(job) and not job.get("secrets"), "PB001-A3",
          f"job {jname}: no `secrets:` passed on")
    for i, step in enumerate(steps_of(job)):
        txt = as_text(step.get("env") or {}) + as_text(step.get("with") or {})
        value_refs = sorted({m.group(1) for m in SECRET_REF.finditer(txt) if not m.group(2)})
        presence = sorted({m.group(1) for m in SECRET_REF.finditer(txt) if m.group(2)})
        name = label(step, i)
        if value_refs:
            check(is_login(step), "PB001-A3",
                  f"{jname}: `{name}` receives secret values {value_refs} and is the login step")
        if presence:
            ok("PB001-A3", f"{jname}: `{name}` only tests {presence} for presence (no value)")
        if "DOCKERHUB_TOKEN" in txt and not is_login(step):
            check(not value_refs or "DOCKERHUB_TOKEN" not in value_refs, "PB001-A3",
                  f"{jname}: `{name}` does not receive the DOCKERHUB_TOKEN value")
token_value_steps = [label(s, i) for j, job in jobs.items() for i, s in enumerate(steps_of(job))
                     if "DOCKERHUB_TOKEN" in [m.group(1) for m in SECRET_REF.finditer(
                         as_text(s.get("env") or {}) + as_text(s.get("with") or {})) if not m.group(2)]]
check(len(token_value_steps) == 1, "PB001-A3",
      "the DOCKERHUB_TOKEN value reaches exactly one step (the login)", f"{token_value_steps}")
for jname, job in jobs.items():
    for i, step in enumerate(steps_of(job)):
        for l in code_lines(run_of(step)):
            if LOGIN_RE.search(l):
                check("--password-stdin" in l and not re.search(r"(--password[= ](?!stdin)|\s-p\s)", l),
                      "PB001-A3", f"login uses --password-stdin, no password argument: {l.strip()}")
        if is_build(step):
            r = run_of(step)
            senv = as_text(step.get("env") or {})
            check("secrets." not in senv, "PB001-A6", f"build step `{label(step, i)}` gets no secret in env")
            args = re.findall(r"--build-arg[ =]+\"?([^\s\"]+)", r)
            check(not [a for a in args if re.search(r"TOKEN|PASSWORD|SECRET|USERNAME|KEY", a, re.I)],
                  "PB001-A6", f"build step passes no secret as --build-arg ({args or 'none'})")
            check("--secret" not in r, "PB001-A6", "build step mounts no --secret")

# ------------------------------------------------------- A6 checkout creds
checkouts = [(j, i, s) for j, job in jobs.items() for i, s in enumerate(steps_of(job))
             if str(s.get("uses", "")).startswith("actions/checkout@")]
check(bool(checkouts), "PB001-A6", "the workflow checks out the repository")
for j, i, s in checkouts:
    pc = (s.get("with") or {}).get("persist-credentials")
    check(pc is False or pc == "false", "PB001-A6", f"{j}: checkout has persist-credentials: false",
          f"got {pc!r}")

# --------------------------------------------------- A7 labels, attestation
if publish:
    steps = steps_of(jobs[publish])
    b = [s for s in steps if is_build(s)]
    br = run_of(b[0]) if b else ""
    for key, pat in (("source", r"\$\{?SERVER_URL\}?/\$\{?REPOSITORY"), ("revision", r"\$\{?GITHUB_SHA\b"),
                     ("version", r"\$\{?VERSION\b")):
        check(bool(re.search(r"--label\s+\"org\.opencontainers\.image\." + key + "=" + pat, br)),
              "PB001-A7", f"build sets label org.opencontainers.image.{key}")
    att = [(i, s) for i, s in enumerate(steps) if str(s.get("uses", "")).startswith("actions/attest-build-provenance@")]
    pushes = [i for i, s in enumerate(steps) if is_push(s)]
    check(len(att) >= 2, "PB001-A7", "provenance is attested for both registries", f"{len(att)} step(s)")
    for i, s in att:
        w = s.get("with") or {}
        check(bool(pushes) and i > max(pushes), "PB001-A7", f"`{label(s, i)}` runs after the push")
        check(w.get("push-to-registry") in (True, "true"), "PB001-A7", f"`{label(s, i)}` pushes the attestation")
        check("outputs" in str(w.get("subject-digest", "")), "PB001-A7",
              f"`{label(s, i)}` attests the pushed digest (step output)")
    subjects = sorted(str((s.get("with") or {}).get("subject-name")) for _, s in att)
    check(len(set(subjects)) == len(subjects) and len(subjects) >= 2, "PB001-A7",
          f"attestations name different images {subjects}")
    smoke = [s for s in steps if is_smoke(s)]
    sr = run_of(smoke[0]) if smoke else ""
    sev = as_text((smoke[0].get("env") if smoke else None) or {})
    check("--expect-labels" in sr or "SMOKE_EXPECT_LABELS" in sev, "PB001-A7",
          "smoke test checks the OCI labels (--expect-labels or SMOKE_EXPECT_LABELS)")

# ------------------------------------------------------- A1 dependabot
try:
    db = load(db_path, db_json)
except Exception as e:  # noqa: BLE001
    bad("PB001-A1", f"{db_path} does not parse: {e}")
    db = None
if db is not None:
    ups = [u for u in (db.get("updates") or []) if isinstance(u, dict)]
    gha = [u for u in ups if u.get("package-ecosystem") == "github-actions"]
    check(db.get("version") == 2, "PB001-A1", "dependabot.yml is version 2")
    check(bool(gha), "PB001-A1", "dependabot covers the github-actions ecosystem")
    check(any(u.get("directory") in ("/", "/.github/workflows") or "/" in (u.get("directories") or [])
              for u in gha), "PB001-A1", "dependabot github-actions entry covers the repository root")
    check(any((u.get("schedule") or {}).get("interval") for u in gha), "PB001-A1",
          "dependabot github-actions entry has a schedule")
PY
  cat "$WORK/py.out"
  n="$(grep -c '^FAIL' "$WORK/py.out" || true)"
  FAILS=$((FAILS + n))
  if ! grep -qE '^(PASS|FAIL)' "$WORK/py.out"; then fail PB001 "workflow checks printed nothing (python error?)"; fi
  if grep -q '^Traceback' "$WORK/py.out"; then fail PB001 "workflow checks crashed (see traceback above)"; fi
fi

# ---- actionlint ----------------------------------------------------------------
if [ "$RUN_ACTIONLINT" = 1 ]; then
  engine="$(container_engine)"
  if command -v actionlint >/dev/null 2>&1; then
    if actionlint -no-color "$WORKFLOW" >"$WORK/al.out" 2>&1; then pass PB001 "actionlint passes"
    else cat "$WORK/al.out"; fail PB001 "actionlint reports problems (above)"; fi
  elif [ -n "$engine" ]; then
    "$engine" run --rm -v "$ROOT:/repo:Z" -w /repo docker.io/rhysd/actionlint:latest -no-color "$WORKFLOW" >"$WORK/al.out" 2>&1
    rc=$?
    if [ "$rc" = 0 ]; then pass PB001 "actionlint passes ($engine image)"
    elif [ "$rc" = 1 ]; then cat "$WORK/al.out"; fail PB001 "actionlint reports problems (above)"
    else skip PB001 "actionlint image could not run (rc=$rc): $(tail -2 "$WORK/al.out" | tr '\n' ' ')"; fi
  else
    skip PB001 "actionlint: neither the binary nor podman/docker is available"
  fi
else
  skip PB001 "actionlint (--no-actionlint)"
fi

# ---- tag logic -------------------------------------------------------------------
if [ "$RUN_TAG_TESTS" = 1 ]; then
  if scripts/test-image-tags.sh >"$WORK/tags.out" 2>&1; then
    pass PB001-A5 "scripts/test-image-tags.sh: $(tail -1 "$WORK/tags.out")"
  else
    grep '^FAIL' "$WORK/tags.out"
    fail PB001-A5 "scripts/test-image-tags.sh: $(tail -1 "$WORK/tags.out")"
  fi
fi

echo
echo "check-workflow.sh: $FAILS failure(s)."
[ "$FAILS" -eq 0 ]
