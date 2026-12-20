#!/usr/bin/env bash
# Static checks of the GitHub workflows: the release workflow, the checks
# workflow it calls (PB001 "Validation checks (tests)", "Workflow (static
# check)") and the library audit (DP001-A7). See design/release.md.
#
# Usage:
#   scripts/check-workflow.sh [--no-actionlint] [--no-tag-tests]
#                             [--checks FILE] [--audit FILE] [WORKFLOW]
#
#   WORKFLOW          the release workflow,
#                     default .github/workflows/container-image.yml
#   --checks FILE     the checks workflow,
#                     default .github/workflows/checks.yml
#   --audit FILE      the library audit workflow,
#                     default .github/workflows/audit.yml
#   --no-actionlint   skip actionlint (it is SKIPped anyway when neither the
#                     binary nor podman/docker with its image is available)
#   --no-tag-tests    do not run scripts/test-image-tags.sh at the end
#
# Every check prints PASS, FAIL or SKIP with the abuse-case ID (PB001-A1 to
# A8, or DP001-A7 for the library audit).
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
CHECKS=".github/workflows/checks.yml"
AUDIT=".github/workflows/audit.yml"
DEPENDABOT=".github/dependabot.yml"
RUN_ACTIONLINT=1
RUN_TAG_TESTS=1
while [ $# -gt 0 ]; do
  case "$1" in
    --no-actionlint) RUN_ACTIONLINT=0 ;;
    --no-tag-tests) RUN_TAG_TESTS=0 ;;
    --checks) [ $# -ge 2 ] || { echo "--checks needs a file" >&2; exit 2; }; CHECKS="$2"; shift ;;
    --audit) [ $# -ge 2 ] || { echo "--audit needs a file" >&2; exit 2; }; AUDIT="$2"; shift ;;
    -h|--help) sed -n '2,/^set /{/^#/p}' "$ROOT/scripts/check-workflow.sh"; exit 0 ;;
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
for file in "$WORKFLOW" "$CHECKS" "$AUDIT"; do
  [ -f "$file" ] || { echo "no workflow file $file" >&2; exit 2; }
done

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
  if m1="$(to_json "$WORKFLOW" "$WORK/workflow.json")" \
    && to_json "$CHECKS" "$WORK/checks.json" >/dev/null \
    && to_json "$AUDIT" "$WORK/audit.json" >/dev/null \
    && to_json "$DEPENDABOT" "$WORK/dependabot.json" >/dev/null; then
    LOADER=json
    echo "YAML parser: $m1"
  else
    fail PB001     "no YAML parser (PyYAML, yq or its image); workflow checks not run"
    LOADER=""
  fi
fi

if [ -n "$LOADER" ]; then
  # The checks print PASS/FAIL/SKIP lines; FAIL lines are counted below.
  python3 -I - "$LOADER" "$WORKFLOW" "$CHECKS" "$AUDIT" "$DEPENDABOT" \
    "$WORK/workflow.json" "$WORK/checks.json" "$WORK/audit.json" "$WORK/dependabot.json" \
    >"$WORK/py.out" 2>&1 <<'PY'
import json
import re
import sys

(loader, wf_path, checks_path, audit_path, db_path,
 wf_json, checks_json, audit_json, db_json) = sys.argv[1:10]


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


class Workflow:
    """A parsed workflow. `tag` starts the messages, except for the release."""

    def __init__(self, path, json_path, tag):
        self.tag = tag
        self.data = load(path, json_path)
        with open(path, encoding="utf-8") as f:
            self.raw = f.read()
        if not isinstance(self.data, dict):
            raise ValueError("not a mapping")
        jobs_ = self.data.get("jobs")
        self.jobs = jobs_ if isinstance(jobs_, dict) else {}
        # YAML 1.1 (PyYAML) reads the key `on` as True.
        on = self.data.get("on", self.data.get(True))
        if isinstance(on, dict):
            self.events = on
        else:
            self.events = {e: None for e in ([on] if isinstance(on, str) else on or [])}


def open_workflow(path, json_path, tag):
    """The workflow, or None (and a FAIL line) when it does not parse."""
    try:
        w = Workflow(path, json_path, tag)
    except Exception as e:  # noqa: BLE001
        bad("PB001", f"{tag}workflow does not parse: {e}")
        return None
    ok("PB001", f"{tag}workflow parses to a mapping (no duplicate keys)")
    return w


release = open_workflow(wf_path, wf_json, "")
checks = open_workflow(checks_path, checks_json, "checks.yml: ")
audit = open_workflow(audit_path, audit_json, "audit.yml: ")
if release is None or checks is None or audit is None:
    sys.exit(0)
wf, raw, jobs = release.data, release.raw, release.jobs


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


# ------------------------------------------ checks shared by both workflows
def check_triggers(w, allowed):
    names = " and ".join(f"`{e}`" for e in sorted(allowed))
    check(set(w.events) == allowed, "PB001-A2", f"{w.tag}the triggers are exactly {names}",
          f"triggers: {sorted(map(str, w.events))}")
    for forbidden in ("pull_request_target", "workflow_run", "pull_request", "workflow_dispatch",
                      "repository_dispatch", "issue_comment", "schedule"):
        if forbidden not in allowed:
            check(forbidden not in w.events, "PB001-A2", f"{w.tag}no `{forbidden}` trigger")
    check("pull_request_target" not in w.raw and "workflow_run" not in w.raw, "PB001-A2",
          f"{w.tag}the text never mentions pull_request_target or workflow_run")


SHA_RE = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+(/[^@\s]+)?@[0-9a-f]{40}$")
TRUSTED_OWNERS = {"actions", "docker", "redhat-actions"}
# The one use without a pin: it comes from the same commit as its caller.
LOCAL_CHECKS = "./.github/workflows/checks.yml"


def check_uses(w, local_jobs=()):
    """Every use is pinned; only the jobs in `local_jobs` may call LOCAL_CHECKS."""
    all_uses = []
    for jname, job in w.jobs.items():
        if isinstance(job, dict) and "uses" in job and jname not in local_jobs:
            all_uses.append((f"job {jname}", job["uses"]))
        for i, step in enumerate(steps_of(job)):
            if isinstance(step, dict) and "uses" in step:
                all_uses.append((f"{jname}: {label(step, i)}", step["uses"]))
    check(bool(all_uses), "PB001-A1", f"{w.tag}workflow uses {len(all_uses)} action(s)")
    for where, uses in all_uses:
        uses_s = str(uses)
        check(bool(SHA_RE.match(uses_s)), "PB001-A1",
              f"{w.tag}`{uses_s}` is pinned to a 40-hex commit SHA ({where})")
        owner = uses_s.split("/")[0]
        check(owner in TRUSTED_OWNERS, "PB001-A1",
              f"{w.tag}`{owner}/...` is a well-known action owner ({', '.join(sorted(TRUSTED_OWNERS))})")
    lines = [l for l in w.raw.splitlines() if re.match(r"^\s*(-\s+)?uses:", l)]
    check(len(lines) == len(all_uses) + len(local_jobs), "PB001-A1",
          f"{w.tag}every `uses:` line in the text is a parsed action (none hidden in a string)",
          f"{len(lines)} lines vs {len(all_uses) + len(local_jobs)} parsed")
    for l in lines:
        if local_jobs and re.fullmatch(r"\s*uses:\s*" + re.escape(LOCAL_CHECKS) + r"\s*(#.*)?", l):
            continue
        check(bool(re.search(r"@[0-9a-f]{40}\s+#\s*v\d+(\.\d+)*\S*\s*$", l)), "PB001-A1",
              f"{w.tag}`uses:` line has a `# vX.Y.Z` version comment: {l.strip()}")


def check_top_permissions(w):
    check(w.data.get("permissions") == {"contents": "read"}, "PB001-A3",
          f"{w.tag}top-level permissions are exactly `contents: read`",
          f"got {w.data.get('permissions')!r}")
    check("write-all" not in w.raw, "PB001-A3", f"{w.tag}the text never says write-all")


def check_no_write(w, jname):
    """The job has no permissions of its own, or a list without any `write`."""
    perms = w.jobs[jname].get("permissions")
    good = perms is None or (isinstance(perms, dict) and set(perms.values()) <= {"read", "none"})
    check(good, "PB001-A3", f"{w.tag}job {jname} (not publishing) has no write permission",
          f"got {perms!r}")


def check_expressions(w):
    for jname, job in w.jobs.items():
        for i, step in enumerate(steps_of(job)):
            r = run_of(step)
            if r:
                check("${{" not in r, "PB001-A8",
                      f"{w.tag}{jname}: `{label(step, i)}` run script has no `${{{{ }}}}`")
        defaults = (job.get("defaults") or {}) if isinstance(job, dict) else {}
        check("${{" not in as_text(defaults), "PB001-A8", f"{w.tag}job {jname}: no expression in defaults")
    check("${{" not in as_text(w.data.get("defaults") or {}), "PB001-A8",
          f"{w.tag}no expression in top-level defaults")
    # Text that a stranger can choose must not appear at all.
    for risky in ("github.event.head_commit.message", "github.event.pull_request.title",
                  "github.event.pull_request.body", "github.event.pull_request.head.ref",
                  "github.event.pull_request.head.label", "github.head_ref", "github.event.commits"):
        check(risky not in w.raw, "PB001-A8", f"{w.tag}workflow never reads `{risky}`")


def check_runners(w, called_jobs=()):
    """GitHub-hosted runner and a timeout. A job that calls a workflow has neither."""
    for jname, job in w.jobs.items():
        if jname in called_jobs:
            continue
        ro = job.get("runs-on")
        check(isinstance(ro, str) and bool(re.fullmatch(r"(ubuntu|macos|windows)-[\w.-]+", ro)),
              "PB001-A2", f"{w.tag}job {jname} runs on a GitHub-hosted runner ({ro})")
        check(job.get("timeout-minutes") is not None, "PB001-A4", f"{w.tag}job {jname} has timeout-minutes")


def check_checkouts(w):
    checkouts = [(j, s) for j, job in w.jobs.items() for s in steps_of(job)
                 if str(s.get("uses", "")).startswith("actions/checkout@")]
    check(bool(checkouts), "PB001-A6", f"{w.tag}the workflow checks out the repository")
    for j, s in checkouts:
        pc = (s.get("with") or {}).get("persist-credentials")
        check(pc is False or pc == "false", "PB001-A6", f"{w.tag}{j}: checkout has persist-credentials: false",
              f"got {pc!r}")


# ---------------------------------------------------------------- A2 triggers
events = release.events
check_triggers(release, {"push"})
push = events.get("push") if isinstance(events.get("push"), dict) else {}
check(push.get("branches") == ["main"], "PB001-A2", "push branches are exactly [main]",
      f"branches: {push.get('branches')!r}")
check(push.get("tags") == ["v*"], "PB001-A2", "push tags are exactly [\"v*\"]",
      f"tags: {push.get('tags')!r}")
check(set(push) <= {"branches", "tags"}, "PB001-A2",
      "push filter has no other keys (branches-ignore, tags-ignore, paths ...)",
      f"keys: {sorted(push)}")

# --------------------------------------------------------------- A1 pinning
local_jobs = [j for j, job in jobs.items() if isinstance(job, dict) and job.get("uses") == LOCAL_CHECKS]
check(len(local_jobs) == 1, "PB001-A4", f"exactly one job calls {LOCAL_CHECKS}", f"jobs: {local_jobs}")
check_uses(release, local_jobs)

# ----------------------------------------------------------- A3 permissions
check_top_permissions(release)
publish_jobs = [j for j, job in jobs.items() if any(is_push(s) for s in steps_of(job))]
check(len(publish_jobs) == 1, "PB001-A4", "exactly one job pushes images",
      f"pushing jobs: {publish_jobs}")
publish = publish_jobs[0] if publish_jobs else None
for jname, job in jobs.items():
    perms = job.get("permissions") if isinstance(job, dict) else None
    check(perms not in ("write-all", "read-all") , "PB001-A3", f"job {jname}: permissions are not write-all/read-all")
    if jname == publish:
        expected = {"contents": "read", "packages": "write", "id-token": "write", "attestations": "write"}
        check(perms == expected, "PB001-A3",
              f"publish job {jname}: permissions are exactly {expected}", f"got {perms!r}")
    else:
        check_no_write(release, jname)

# ------------------------------------------------- A8 no expressions in run
check_expressions(release)

# ------------------------------------------- A4 the checks run before the image
for jname in local_jobs:
    job = jobs[jname]
    for key, why in (("if", "a skipped job would not check anything"),
                     ("continue-on-error", "a failure would not count"),
                     ("secrets", "the checks run unreviewed code"),
                     ("with", "the checks take no inputs")):
        check(key not in job, "PB001-A3" if key == "secrets" else "PB001-A4",
              f"job {jname} (calls the checks) has no `{key}:`", why)
if publish:
    needs = jobs[publish].get("needs") or []
    needs = [needs] if isinstance(needs, str) else needs
    check(any(j in needs for j in local_jobs), "PB001-A4",
          f"publish job {publish} needs the job that calls the checks", f"needs: {needs}")
    check("if" not in jobs[publish], "PB001-A4",
          f"publish job {publish} has no `if:` (it could run after a failure)",
          f"if: {jobs[publish].get('if')!r}")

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
check_runners(release, local_jobs)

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
check_checkouts(release)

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

# ---------------------------- workflows that run code from pull requests
def texts(node):
    """Every key and value as text. YAML comments are gone; shell comments are
    dropped too, unless they hold an expression, which GitHub still fills in."""
    if isinstance(node, dict):
        for k, v in node.items():
            yield str(k)
            if k == "run" and isinstance(v, str):
                yield from (l for l in v.splitlines() if "${{" in l)
                yield from code_lines(v)
            else:
                yield from texts(v)
    elif isinstance(node, list):
        for v in node:
            yield from texts(v)
    else:
        yield str(node)


# Expressions ignore case. toJSON(github) holds the token as well.
TOKEN_REF = re.compile(r"\bsecrets\b|\bgithub\s*\.\s*token\b|\bgithub\s*\[|\bgithub_token\b"
                       r"|tojson\(\s*github\s*\)", re.I)
PUBLISH_RE = re.compile(r"\bgit[ \t]+(\S+[ \t]+)*?push\b|\bgh[ \t]+release\b|\bcargo[ \t]+(publish|login)\b")


def check_unreviewed(w):
    """The rules for a workflow that runs code nobody has reviewed yet."""
    check(not w.events.get("pull_request"), "PB001-A2",
          f"{w.tag}`pull_request` has no filter (every pull request is checked)",
          f"got {w.events.get('pull_request')!r}")
    check_uses(w)
    check_top_permissions(w)
    check_expressions(w)
    check_runners(w)
    check_checkouts(w)
    found = [t for t in texts(w.data) if TOKEN_REF.search(t)]
    check(not found, "PB001-A3", f"{w.tag}no reference to secrets or the GitHub token", f"{found}")
    for jname, job in w.jobs.items():
        check_no_write(w, jname)
        check("environment" not in job, "PB001-A2", f"{w.tag}job {jname} has no `environment:`")
        sends = [label(s, i) for i, s in enumerate(steps_of(job))
                 if is_login(s) or is_push(s) or any_line(PUBLISH_RE, run_of(s))]
        check(not sends, "PB001-A2", f"{w.tag}job {jname} logs in nowhere and pushes nothing", f"steps: {sends}")


def check_required(w, ident, required):
    """The steps that must run, and whose failure must count. `required` gives
    two patterns per step. The first finds the step. The second is the whole
    script, so `|| true`, a pipe, `set +e` or a skipped test cannot hide.
    Returns the job and step number of each step found."""
    for jname, job in w.jobs.items():
        # A skipped job counts as passed.
        check("if" not in job, ident, f"{w.tag}job {jname} has no `if:`")
        soft = [label(s, i) for i, s in enumerate(steps_of(job)) if "continue-on-error" in s]
        check("continue-on-error" not in job and not soft, ident,
              f"{w.tag}job {jname} and its steps have no continue-on-error", f"steps: {soft}")
    where = {}
    for what, (find, exact) in required.items():
        hits = [(j, i, s) for j, job in w.jobs.items() for i, s in enumerate(steps_of(job))
                if any_line(re.compile(find), run_of(s))]
        check(len(hits) == 1, ident, f"{w.tag}exactly one step runs the {what}",
              f"steps: {[label(s, i) for _, i, s in hits]}")
        for j, i, s in hits:
            where[what] = (j, i)
            script = "\n".join(code_lines(run_of(s))).strip()
            check(bool(re.fullmatch(exact, script)), ident,
                  f"{w.tag}{what}: the script is only the expected command, its failure is not hidden",
                  f"got {script!r}")
            odd = sorted({"if", "shell", "working-directory"} & set(s))
            check(not odd, ident, f"{w.tag}{what}: the step has no if:, shell: or working-directory:",
                  f"has {odd}")
    check("defaults" not in w.data and not any("defaults" in job for job in w.jobs.values()),
          ident, f"{w.tag}no `defaults:` (a custom shell could hide a failure)")
    return where


def install_re(tool):
    """Finds `cargo install` of the tool; the group is the version."""
    return re.compile(r"cargo install\b.*\b" + re.escape(tool) + r"(?:@|\b.*--version[ =])\s*\"?([^\s\"]+)")


def check_tool(w, ident, tool):
    """The cache of a cargo tool follows its version. Returns the installed
    versions, also when the workflow keeps the version in a variable."""
    versions = []
    for job in w.jobs.values():
        for i, step in enumerate(steps_of(job)):
            for l in code_lines(run_of(step)):
                m = install_re(tool).search(l)
                if not m:
                    continue
                env = {**(w.data.get("env") or {}), **(job.get("env") or {}), **(step.get("env") or {})}
                var = re.fullmatch(r"\$\{?(\w+)\}?", m.group(1))
                versions.append(str(env.get(var.group(1))) if var else m.group(1))
                # A cache hit skips the install, so the key must hold the version.
                for s in steps_of(job)[:i]:
                    given = s.get("with") or {}
                    if tool not in str(given.get("path", "")):
                        continue
                    key = str(given.get("key"))
                    check(bool(re.search(r"\benv\." + var.group(1) + r"\b", key)) if var else m.group(1) in key,
                          ident, f"{w.tag}the {tool} cache key holds the version", f"key {key!r}")
                    check("restore-keys" not in given, ident,
                          f"{w.tag}the {tool} cache has no restore-keys (could be another version)")
    return versions


# ------------------------------------------------------ the checks workflow
check_triggers(checks, {"pull_request", "workflow_call"})
check(not checks.events.get("workflow_call"), "PB001-A2",
      f"{checks.tag}`workflow_call` takes no inputs and no secrets",
      f"got {checks.events.get('workflow_call')!r}")
check_unreviewed(checks)
LOCKED = r"( --locked)?"
where = check_required(checks, "PB001-A4", {
    "formatting": (r"\bcargo fmt\b", r"cargo fmt( --all)? --check"),
    "clippy (server)": (r"\bcargo clippy\b.*--features ssr\b",
                        rf"cargo clippy{LOCKED} --features ssr --all-targets -- -D warnings"),
    "clippy (browser)": (r"\bcargo clippy\b.*--features hydrate\b",
                         rf"cargo clippy{LOCKED} --lib --features hydrate"
                         r" --target wasm32-unknown-unknown -- -D warnings"),
    "build": (r"\bcargo leptos build\b", r"cargo leptos build"),
    "tests": (r"\bscripts/db\.sh test\b", rf"scripts/db\.sh test{LOCKED}"),
})
if "build" in where and "tests" in where:
    check(where["build"][0] == where["tests"][0] and where["build"][1] < where["tests"][1], "PB001-A4",
          f"{checks.tag}the build runs before the tests, in the same job", f"{where}")
with open("Containerfile", encoding="utf-8") as f:
    image_versions = set(install_re("cargo-leptos").findall(f.read()))
check(len(image_versions) == 1, "PB001-A4", "the Containerfile installs one cargo-leptos version",
      f"{sorted(image_versions)}")
versions = check_tool(checks, "PB001-A4", "cargo-leptos")
check(bool(versions) and set(versions) == image_versions, "PB001-A4",
      f"{checks.tag}cargo-leptos has the same version as in the Containerfile",
      f"{versions} vs {sorted(image_versions)}")

# ------------------------------------------------------- the audit workflow
check_triggers(audit, {"push", "pull_request", "schedule"})
check(audit.events.get("push") == {"branches": ["main"]}, "DP001-A7",
      f"{audit.tag}push is exactly branches [main], without tags or other filters",
      f"got {audit.events.get('push')!r}")
schedule = audit.events.get("schedule")
check(isinstance(schedule, list) and bool(schedule)
      and all(isinstance(e, dict) and e.get("cron") for e in schedule), "DP001-A7",
      f"{audit.tag}the schedule has at least one cron time", f"got {schedule!r}")
check_unreviewed(audit)
check_required(audit, "DP001-A7", {"audit": (r"\bcargo audit\b", r"cargo audit")})
versions = check_tool(audit, "DP001-A7", "cargo-audit")
check(len(versions) == 1 and bool(re.fullmatch(r"\d+\.\d+\.\d+", versions[0])), "DP001-A7",
      f"{audit.tag}cargo-audit is installed once, in a fixed version", f"{versions}")
# A new warning must not stop a release: it may be the one that fixes it.
check("workflow_call" not in audit.events, "DP001-A7", f"{audit.tag}no other workflow can call it")
for w, name in ((release, "the release workflow"), (checks, "checks.yml")):
    calls = [str(x.get("uses")) for job in w.jobs.values() for x in [job, *steps_of(job)]
             if "audit.yml" in str(x.get("uses"))]
    runs = [label(s, i) for job in w.jobs.values() for i, s in enumerate(steps_of(job))
            if any_line(re.compile(r"\bcargo[ -]audit\b"), run_of(s))]
    check(not calls and not runs, "DP001-A7", f"{name} does not depend on the audit", f"{calls + runs}")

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
# run_actionlint FILE: checks one file. The container only sees the repository,
# so a file from elsewhere goes in through stdin.
run_actionlint() {
  local file="$1" engine rc how
  engine="$(container_engine)"
  if command -v actionlint >/dev/null 2>&1; then
    how="actionlint"
    actionlint -no-color "$file" >"$WORK/al.out" 2>&1
  elif [ -n "$engine" ]; then
    how="$engine image"
    local path; path="$(realpath "$file")"
    case "$path" in
      "$ROOT"/*) "$engine" run --rm -v "$ROOT:/repo:Z" -w /repo docker.io/rhysd/actionlint:latest \
        -no-color "${path#"$ROOT"/}" >"$WORK/al.out" 2>&1 ;;
      *) "$engine" run --rm -i docker.io/rhysd/actionlint:latest -no-color - <"$file" >"$WORK/al.out" 2>&1 ;;
    esac
  else
    skip PB001 "actionlint: neither the binary nor podman/docker is available"; return
  fi
  rc=$?
  if [ "$rc" = 0 ]; then pass PB001 "actionlint passes on $file ($how)"
  elif [ "$rc" = 1 ]; then cat "$WORK/al.out"; fail PB001 "actionlint reports problems in $file (above)"
  else skip PB001 "actionlint could not run on $file (rc=$rc): $(tail -2 "$WORK/al.out" | tr '\n' ' ')"; fi
}

if [ "$RUN_ACTIONLINT" = 1 ]; then
  run_actionlint "$WORKFLOW"
  run_actionlint "$CHECKS"
  run_actionlint "$AUDIT"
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
