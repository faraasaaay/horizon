"""Mod-first design approval. Run only the base branch's copy. Treat PR content as data.

The labels and the bot's progress note are views. For claims and every merge decision, read
the proposal, head and original reviewer comments again, including all pages.
"""
from __future__ import annotations

import base64
import hashlib
import json
import os
import re
import sys
import tomllib
from collections import Counter
from dataclasses import dataclass
from itertools import groupby
from pathlib import Path

if __package__:
    from . import nightly_set as ns, pr_labels
else:
    import nightly_set as ns
    import pr_labels

LABELS = {
    "needs-design": ("fbca04", "Waiting for a mod-first design decision"),
    "design-approved": ("0e8a16", "Design approved for this revision"),
    "belongs-in-mod": ("5319e7", "Build this in a mod or shared library"),
}
QUESTIONS = ("Limitation", "Existing API", "Mod or library", "Smallest primitive",
             "Other uses", "Compatibility", "Performance")
LINK = re.compile(r"^Design:[ \t]*#([1-9][0-9]{0,8})[ \t]*$", re.I | re.M)
COMMAND = re.compile(r"/design (hold|mod|approve [a-f0-9]{16})")
API_SIGNALS = {"mod API declaration", "capability or wire contract", "engine extension point"}
TEST_FILE = re.compile(r"/(?:tests?|fixtures)(?:[/.]|_|$)|_tests\.rs$")
BUNDLED_MANIFEST = re.compile(r"extras/mods/[^/]+/horizon-mod\.toml")
REGISTER_CALL = r"\b(?:register_builtin(?:_mod)?|hooks::register|pack_browser::register)\s*\("
REGISTRATION = re.compile(
    REGISTER_CALL
    + r"|(?:^|\[)\s*(?:\w+::)*BuiltinMod\s*\{"
    r"|^(?:built|manifest_toml|entry)\s*:\s*(?:\w+::)+(?:BUILT|MANIFEST_TOML|entry)\b"
    r"|(?:^|\[)\s*&(?:\w+::)+(?:HOOKS|PROVIDER)\b"
)
INLINE_TESTS = re.compile(r"^([ \t]*)#\[cfg\(test\)\]\s*mod\s+\w+\s*\{[ \t]*\n.*?^\1\}[ \t]*$", re.M | re.S)
MARK = "<!-- horizon-design -->"
ACTIONS_ID = 41898282
GUIDE = "docs/design/mod-first.md"

# Only the policy on the base branch defines these one-time moves. Retire each row
# once shipped. A request to bundle another provider needs its own proposal.
EXTRACTION_DESIGN = 32584
OFFICIAL = "crates/horizon-official/src/lib.rs"


@dataclass(frozen=True)
class Extraction:
    source: str
    moved: tuple[str, ...]
    adapters: tuple[str, ...]


# Paths relative to crates/horizon-. The old declarations must leave the named
# implementation and appear in production code in the new mod.
EXTRACTIONS = {
    "reconnect": Extraction("client/src/reconnect.rs", ("struct Tracker", "const DELAYS"), (
        "client-lib/Cargo.toml", "client/src/build_mismatch.rs", "client/src/last_server.rs",
        "client/src/game/interface/extras/reconnect.rs", "client-render/src/extras.rs",
        "client-ui/src/options_ui/tests/interaction.rs", "hooks/src/lib.rs", "hooks/src/disconnect.rs")),
    "fullbright": Extraction("client/src/game/interface/player_hooks.rs", ('"key.fullbright"',), (
        "client/Cargo.toml", "client-ui/Cargo.toml", "client-ui/src/graphics_ui.rs",
        "client-ui/src/graphics_ui/items.rs", "client-ui/src/graphics_ui/screen_tests.rs",
        "client/src/game/interface/fullbright_key_tests.rs", "client/src/game/interface/options.rs",
        "hooks/src/actions.rs")),
    "dynamic-lights": Extraction("client/src/game/interface/dynamic_lights.rs", ("fn brighter",), (
        "client/Cargo.toml", "client-render/src/dynamic_light.rs", "hooks/src/lib.rs",
        "hooks/src/dynamic_lights.rs", "client/src/game/native_hooks/shared/particle_count_tests.rs")),
    "pvp-hud": Extraction("pvp-hud/src/pvp_hud.rs", ("struct Combo", "struct Clicks", "struct Speed", "struct Reach"), (
        "client/src/game/entities/pvp.rs", "client/src/game/modding/mods/mod.rs",
        "hooks/src/hud.rs", "hooks/src/hud/tracker.rs")),
}


def visible(body):
    return re.sub(r"<!--.*?(?:-->|\Z)", "", (body or "").replace("\r", ""), flags=re.S)


def missing(body):
    sections = re.split(r"^###[ \t]+([^\n]+)$", visible(body), flags=re.M)
    answers = {title.strip() for title, text in zip(sections[1::2], sections[2::2])
               if text.strip() and text.strip() != "_No response_"}
    return [q for q in QUESTIONS if q not in answers]


def labels(item):
    return {label["name"].lower() for label in item.get("labels", [])}


def proposal(issue):
    return bool(re.match(r"^(mod api|design)\s*:", issue.get("title", "").strip(), re.I)
                or "### Smallest primitive" in visible(issue.get("body")))


def game_change(path, patch):
    """A launcher change can touch shared icons, packaging or reflow existing Rust in the game."""
    if not path.startswith("crates/horizon-") or path.startswith((
        "crates/horizon-launcher", "crates/horizon-stage/", "crates/horizon-theme/",
        "crates/horizon-mod-package/", "crates/horizon-mod-api-gen/", "crates/horizon-mod-surface/",
    )):
        return False
    if not patch:
        return True

    def compact(prefix):
        return "".join("".join(line[1:].split()) for line in patch.splitlines() if line.startswith(prefix))

    return compact("+") != compact("-")


def moved(f):
    """A crate's own source file under a new name or folder, unchanged. GitHub lists it without a patch."""
    old, path = f.get("previous_filename") or "", f["filename"]
    return (f["status"] == "renamed" and f.get("changes") == 0 and "/src/" in old and not TEST_FILE.search(old)
            and old.split("/src/")[0] == path.split("/src/")[0])


def manifest_identity(lines, side):
    for line in lines:
        if not line.startswith(side) or "=" not in line:
            continue
        # TOML allows quoted keys, escaped strings and trailing comments.
        try:
            fields = tomllib.loads(line[1:])
        except tomllib.TOMLDecodeError:
            # A diff can show only part of a multiline value.
            if line[1:].partition("=")[0].strip().strip("'\"") in ("id", "builtin"):
                yield line[1:].strip()
            continue
        if "id" in fields:
            yield ("id", str(fields["id"]))
        if fields.get("builtin") is True:
            yield "builtin"


def registration_context(lines, blob):
    """Fill gaps between hunks with unchanged lines from the exact head blob."""
    head = blob.splitlines()
    full, pos = [], 0
    for line in lines:
        if match := re.match(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@", line):
            start = int(match[1]) - (0 if match[2] == "0" else 1)
            if not pos <= start <= len(head):
                return lines
            full.extend(" " + s for s in head[pos:start])
            pos = start
            continue
        if line.startswith((" ", "+")):
            if pos >= len(head) or line[1:] != head[pos]:
                return lines
            pos += 1
        full.append(line)
    full.extend(" " + s for s in head[pos:])
    return full


def registrations(lines, side):
    # Keep unchanged context on both sides, including the call above an edited argument.
    # Only skip complete rustfmt-style test modules in the available context.
    source = "\n".join(line[1:].partition("//")[0] if line.startswith((" ", side)) else "@@"
                       for line in lines if line.startswith((" ", side, "@@")))
    for hunk in re.split(r"^@@$", source, flags=re.M):
        code = INLINE_TESTS.sub("", hunk)
        code = re.sub(f"({REGISTER_CALL})\\s+", r"\1", code)
        for line in code.splitlines():
            if REGISTRATION.search(line.strip()):
                yield "".join(line.split()).replace("horizon_game::BuiltinMod", "BuiltinMod")


def new_bundled_provider(files, read_blob=None):
    """A package can be added and wired into the executable in separate PRs."""
    added, removed = Counter(), Counter()
    remaining = 4  # Bound extra GitHub reads per decision. Otherwise use the conservative diff.
    for f in files:
        path, status = f["filename"], f["status"]
        if BUNDLED_MANIFEST.fullmatch(path):
            if status == "removed":
                continue
            if status == "renamed" and BUNDLED_MANIFEST.fullmatch(f.get("previous_filename") or ""):
                if f.get("changes") == 0:
                    continue
            elif status != "modified":
                return True
            owner, entries = path, manifest_identity
        elif (path.startswith(("crates/horizon-official/src/", "crates/horizon-mod-host/src/"))
              and path.endswith(".rs") and not TEST_FILE.search(path) and not moved(f)):
            # Only cancel moves within the same crate. Removing an example or a server
            # registration must not mask a new registration in the official client.
            owner, entries = path.split("/src/")[0], registrations
        else:
            continue
        lines = (f.get("patch") or "").splitlines()
        # A large diff can be missing or incomplete. A rename from outside the
        # registration crate can bring in code even with zero line edits.
        if not lines and status != "removed" and (status != "modified" or f.get("additions") != 0):
            return True
        if sum(line.startswith("+") for line in lines) < (f.get("additions") or 0):
            return True
        if (entries is registrations and status == "modified" and read_blob and remaining
                and re.fullmatch("[0-9a-f]{40}", f.get("sha") or "")
                and any(REGISTRATION.search(line[1:].strip()) or "cfg(test)" in line for line in lines)):
            remaining -= 1
            if blob := read_blob(f["sha"]):
                lines = registration_context(lines, blob)
        added.update((owner, entry) for entry in entries(lines, "+"))
        removed.update((owner, entry) for entry in entries(lines, "-"))
    return bool(added - removed)


def reasons(pr, files, growth=False, read_blob=None):
    """Early signals for the issue/PR bot and queue. verify also has the actual SDK comparison."""
    found = set()
    if growth:
        found.add("new public SDK items or wire calls")
    if new_bundled_provider(files, read_blob):
        found.add("new bundled provider")
    kinds = set(pr_labels.kind_of(pr.get("body"), pr.get("title"))) | labels(pr)
    # File splits often move whole modules under modding/. Ignore declarations moved verbatim.
    removed = {line[1:].strip() for f in files if f["filename"].endswith(".rs")
               for line in (f.get("patch") or "").splitlines() if line.startswith("-")}
    for f in files:
        path = f["filename"]
        if f["status"] == "removed":
            continue
        patch = f.get("patch") or ""
        plus = "\n".join(line[1:].strip() for line in patch.splitlines()
                         if line.startswith("+") and line[1:].strip() not in removed)
        if path == "tools/layers.json" and (not patch or re.search(r':\s*"platform"', plus)):
            found.add("platform crate")
        if not path.endswith(".rs") or not path.startswith("crates/") or "/src/" not in path:
            continue
        if TEST_FILE.search(path) or moved(f):
            continue
        if kinds & {"feature", "extra"} and game_change(path, patch):
            found.add("new game feature")
        # A generator's own Rust helpers are not exported mod API. Its emitted wire contracts still count.
        sdk = path.startswith(("crates/horizon-mod-vocab/", "crates/horizon-mod-api/"))
        if sdk:
            if not patch or re.search(r"^(?:pub (?:unsafe )?(?:fn|enum|trait|struct|type|const|use|mod)\b"
                                      r"|#\[(?:hook|wire)\b|fn \w+\s*\([^)]*\).*;)", plus, re.M):
                found.add("mod API declaration")
            if "/host/" in path and re.search(r"^fn \w+\s*\(", plus, re.M):
                found.add("mod API declaration")
        if sdk or path.startswith("crates/horizon-mod-api-gen/"):
            if re.search(r"^pub (?:const|static) \w+:\s*(?:\w+::)*(?:Item|Entity)?CapabilityKey\b", plus, re.M):
                found.add("capability or wire contract")
            if re.search(r"/(?:wire/|wire\.rs|capability_providers\.rs)", path) and (
                    not patch or re.search(r'\b(?:since|REVISION|capability|provider|handler)\b|=>|\("(Block|Item|Entity)"',
                                           plus, re.I)):
                found.add("capability or wire contract")
        if re.search(r"#\[(?:mod_api::)?(?:replaceable|host_call)\b", plus):
            found.add("engine extension point")
        if f["status"] == "added" and re.search(r"/(?:extras|modding|native_hooks)/|/game/native_\w+\.rs$", path):
            if not patch or re.search(r"^(?:pub(?:\(\w+\))? )?(?:struct|enum|fn|trait) ", plus, re.M):
                found.add("new built-in or mod subsystem")
    return sorted(found)


def patch_text(f, side):
    return "\n".join(line[1:] for line in f["patch"].splitlines() if line.startswith(side))


def production(f, side):
    # Only skip test modules contained entirely in one run of changed lines.
    code = []
    for changed, block in groupby(f["patch"].splitlines(), key=lambda line: line.startswith(side)):
        if changed:
            source = "\n".join(line[1:].partition("//")[0] for line in block)
            code.append(INLINE_TESTS.sub("", source))
    return "\n".join(code)


def mod_source(by_path, root):
    """Only count unconditional declarations in the crate root and its direct modules."""
    def unconditional(path):
        if path not in by_path or TEST_FILE.search(path):
            return ""
        # The new files are complete. Stop at an item whose build or source we
        # cannot establish, including standalone tests and conditional modules.
        return re.split(r"#\s*!?\s*\[\s*(?:cfg|cfg_attr|test|path)\b|/\*",
                        production(by_path[path], "+"), maxsplit=1)[0]

    lib = unconditional(root + "src/lib.rs")
    modules = set(re.findall(r"^(?:pub(?:\(\w+\))? )?mod (\w+);", lib, re.M))
    return "\n".join([lib] + [unconditional(root + "src/" + name + suffix)
                              for name in modules for suffix in (".rs", "/mod.rs")])


def one_registration(f, crate):
    """Compare like the normal gate, including registrations of existing packages."""
    # The normal detector recognizes known names. For the standing exception,
    # also reject new imports and calls through aliases (including existing ones).
    added = production(f, "+")
    if re.search(r"\b(?:use|as)\b", added):
        return False
    calls = Counter(line for line in map(str.strip, added.splitlines())
                    if "(" in line and not re.fullmatch(r'log::warn!\("[^"]*"\);', line))
    allowed = {"horizon_game::register_builtin_mod(builtin);"}
    if crate == "horizon_reconnect":
        allowed.update({"if let Err(e) = hooks::disconnect::register(&horizon_reconnect::HOOKS) {",
                        "horizon_reconnect::entry()"})
    elif crate == "horizon_fullbright":
        allowed.add("if let Err(e) = horizon_fullbright::register_mapping() {")
    if calls - Counter(allowed):
        return False

    lines = f["patch"].splitlines()
    before = Counter(registrations(lines, "-"))
    after = Counter(registrations(lines, "+"))
    # The first move can fold the inline inventory registration into a table.
    inline = "horizon_game::register_builtin_mod(BuiltinMod{"
    if before[inline] and not after[inline]:
        before[inline] -= 1
        before.update(["BuiltinMod{", "horizon_game::register_builtin_mod(builtin);"])
    before.update(["BuiltinMod{", f"built:{crate}::BUILT,", f"manifest_toml:{crate}::MANIFEST_TOML,"])
    # Reconnect installs the compatibility adapter in its entry closure.
    if "horizon_reconnect::entry()" not in calls:
        before.update([f"entry:{crate}::entry,"])
    return after == before


def extraction_scope(pr, signals, files, name):
    """Return a reason to require a separate proposal, or None for a covered move.

    Check structure, not semantics. Compatibility, the player's defaults and the
    size of private adapters still need evidence and ordinary technical review.
    """
    kinds = set(pr_labels.ticked(pr.get("body"))) | labels(pr)
    if (pr["base"]["ref"] != "main" or "feature" in kinds or pr_labels.titled(pr.get("title"))[0] == "feature"
            or "new bundled provider" not in signals
            or set(signals) - {"new bundled provider", "new game feature"}):
        return "Only existing client extras without new design requirements are covered."
    by_path = {f["filename"]: f for f in files}
    if len(by_path) != len(files):
        return "The changed file list is ambiguous."
    scope = EXTRACTIONS[name]
    root = f"extras/mods/{name}/"
    source = "crates/horizon-" + scope.source
    allowed = {"Cargo.lock", "Cargo.toml", "tools/layers.json", "docs/extras.md", "docs/layers.md",
               OFFICIAL, "crates/horizon-official/Cargo.toml", "crates/horizon-platform/src/lib.rs", source}
    allowed.update("crates/horizon-" + path for path in scope.adapters)
    for path, f in by_path.items():
        if path.startswith(root):
            relative = path[len(root):]
            if f["status"] != "added" or not re.fullmatch(r"(?:Cargo\.toml|horizon-mod\.toml|src/[\w/]+\.rs)", relative):
                return "Expected a new mod package with only its manifests and Rust sources."
        elif path not in allowed or f["status"] not in ("modified", "added"):
            return "The diff goes beyond the files covered for this extra."
        lines = (f.get("patch") or "").splitlines()
        if (not lines or sum(line.startswith("+") for line in lines) != f.get("additions")
                or sum(line.startswith("-") for line in lines) != f.get("deletions")):
            return "The extraction requires complete file patches."
        if path.endswith(".rs") and re.search(r"#\[\s*(?:\w+::)*(?:host_call|replaceable|wire|hook)\b",
                                              patch_text(f, "+")):
            return "A new extension point needs its own design."
        if path == "crates/horizon-client-render/src/extras.rs" and re.search(
                r"^\s*pub\s+\w+\s*:", patch_text(f, "+"), re.M):
            return "Keep existing settings and defaults."
        if path in ("crates/horizon-hooks/src/lib.rs", "crates/horizon-platform/src/lib.rs") and re.search(
                r"\b(?:fn|struct|trait|enum|impl|static|const)\s+\w+", patch_text(f, "+")):
            return "Only re-export an internal adapter through the existing platform."

    if not {source, OFFICIAL, root + "src/lib.rs", root + "Cargo.toml", "tools/layers.json"} <= by_path.keys():
        return "Expected the old implementation, a new mod and its official client registration."
    mod_id = "horizon_" + name.replace("-", "_")
    crate = mod_id + ("_mod" if name == "pvp-hud" else "")
    package = crate.replace("_", "-")
    try:
        manifest = tomllib.loads(patch_text(by_path[root + "horizon-mod.toml"], "+"))
        cargo = tomllib.loads(patch_text(by_path[root + "Cargo.toml"], "+"))
    except (ValueError, RecursionError):
        return "Could not read the new mod manifests."
    if (set(manifest) - {"id", "name", "version", "description", "authors", "api", "side", "builtin",
                         "default_enabled", "capabilities"}
            or manifest.get("id") != mod_id or manifest.get("builtin") is not True
            or manifest.get("side") != "client" or manifest.get("default_enabled") is not True
            or manifest.get("capabilities") != ["registries"] or not isinstance(cargo.get("package"), dict)
            or cargo["package"].get("name") != package):
        return "The package identity, side, default availability or capabilities differ from the approved move."
    layers = by_path["tools/layers.json"]
    if layers["deletions"] or patch_text(layers, "+").strip() != f'"{package}": "horizon",':
        return "Only the new Horizon crate belongs in the layer map."

    old = by_path[source]
    new = mod_source(by_path, root)
    removed, added = production(old, "-"), production(old, "+")
    for marker in scope.moved:
        prefix = "" if marker.startswith('"') else r"^[ \t]*(?:pub(?:\(\w+\))? )?"
        pattern = re.compile(prefix + re.escape(marker) + r"(?!\w)", re.M)
        if not pattern.search(removed) or pattern.search(added) or not pattern.search(new):
            return "The existing implementation must move from the client into the matching mod."
    if not any((TEST_FILE.search(path) or "#[test]" in patch_text(f, "+")) and "assert" in patch_text(f, "+")
               for path, f in by_path.items() if path.endswith(".rs")):
        return "Include tests for the existing behavior and disabling the mod."
    if not one_registration(by_path[OFFICIAL], crate):
        return "Expected just the matching official client registration."
    return None


@dataclass(frozen=True)
class Decision:
    label: str = ""
    message: str = ""
    token: str = ""

    @property
    def blocked(self):
        return self.label in ("needs-design", "belongs-in-mod")


def revision(*parts):
    return hashlib.sha256(json.dumps(parts, ensure_ascii=False).encode()).hexdigest()[:16]


def latest(comments, reviewers, excluded, *, council_approval=False):
    """Only original, single-line human commands count. Edited decisions cannot grant approval."""
    for c in reversed(comments):
        user = c.get("user") or {}
        if user.get("type") != "User" or user.get("id") not in reviewers:
            continue
        if user["id"] in excluded and not council_approval:
            continue
        if m := COMMAND.fullmatch((c.get("body") or "").strip()):
            # An edited decision can't grant approval or revive a prior one.
            if not c.get("created_at") or c["created_at"] != c.get("updated_at"):
                return "hold"
            # A standing hold applies even to a later PR by the reviewer who placed it.
            if council_approval and m[1].startswith("approve ") and (
                    user["id"] in excluded or not ns.on_council(user["id"])):
                continue
            return m[1]
    return ""


def decide(command, token):
    if command == "mod":
        return Decision("belongs-in-mod", "Keep this feature in a mod or shared library. "
                        "A reviewer can reopen the design with `/design hold` after a revision.")
    if command == f"approve {token}":
        return Decision("design-approved", f"Approved revision `{token}`.", token)
    return Decision("needs-design", f"An independent design reviewer can approve with `/design approve {token}`.", token)


def issue_decision(issue, comments, reviewers, exclude=None):
    if "pull_request" in issue or issue.get("state") != "open":
        return Decision("needs-design", "Link an open design issue in this repository.")
    author = issue["user"]["id"]
    standing = issue["number"] == EXTRACTION_DESIGN
    command = latest(comments, reviewers, {author, exclude}, council_approval=standing)
    if command == "mod":
        return decide(command, "")
    if unanswered := missing(issue.get("body")):
        return Decision("needs-design", "Answer these design questions in the issue — " + ", ".join(unanswered) + ".")
    token = revision("issue", issue["number"], author, issue["title"], issue["body"])
    if standing and command != f"approve {token}":
        return Decision("needs-design", "An independent council member can record the standing decision "
                        f"with `/design approve {token}`.", token)
    return decide(command, token)


def pull_decision(pr, signals, comments, reviewers, issue_lookup, files=()):
    author = pr["user"]["id"]
    command = latest(comments, reviewers, {author})
    links = LINK.findall(visible(pr.get("body")))
    if command == "mod":
        return decide(command, "")
    if not (signals or links or command):
        return Decision()
    if len(links) != 1:
        return Decision("needs-design", "Add one line `Design: #123` linking the approved proposal.")
    n = int(links[0])
    issue, discussion = issue_lookup(n)
    if issue["number"] != n:
        return Decision("needs-design", "Link the current design issue in this repository.")
    design = issue_decision(issue, discussion, reviewers, author)
    if design.blocked:
        return Decision(design.label, f"Resolve the design on #{n} first. "
                        "Its approval must be independent of the PR author.")
    if n == EXTRACTION_DESIGN:
        names = [name for name in EXTRACTIONS
                 if any(f["filename"] == f"extras/mods/{name}/horizon-mod.toml" for f in files)]
        if len(names) != 1:
            return Decision("needs-design", "Move one listed client extra or link a separate design.")
        name = names[0]
        if why := extraction_scope(pr, signals, files, name):
            return Decision("needs-design", f"{why} Narrow the change or link a separate design.")
        # Lifting a hold restores coverage for this move only. Re-evaluate the diff on every push.
        token = revision("extraction", pr["number"], author, name, n, design.token)
        if command and command != f"approve {token}":
            return Decision("needs-design", f"An independent reviewer can restore standing coverage for "
                            f"`{name}` and later qualifying pushes here with `/design approve {token}`.", token)
        return Decision("design-approved", f"Covered by the standing design #{n} for `{name}`. "
                        "Check existing settings, compatibility and disabling the mod in code review. "
                        "No separate PR design command is needed.", token)
    # A different proposal, a different PR or any push requires a new scope check.
    token = revision("pr", pr["number"], author, pr["head"]["sha"], n, design.token)
    return decide(command, token)


class Github:
    def __init__(self, repo):
        self.repo = repo
        root = Path(__file__).resolve().parents[2]
        trusted = ns.read_reviewers((root / ns.REVIEWERS).read_text())
        self.reviewers = ns.read_council((root / ns.COUNCIL).read_text())
        if not trusted.paused:
            self.reviewers |= trusted.members.keys()

    def get(self, path):
        return json.loads(ns.gh("api", f"repos/{self.repo}/{path}"))

    def pages(self, path):
        pages = ns.gh("api", "--paginate", "--slurp", f"repos/{self.repo}/{path}?per_page=100")
        return [v for page in json.loads(pages) for v in page]

    def comments(self, number):
        return self.pages(f"issues/{number}/comments")

    def read_blob(self, sha):
        try:
            blob = self.get(f"git/blobs/{sha}")
            if blob.get("encoding") == "base64" and len(blob["content"]) <= 1_000_000:
                return base64.b64decode(blob["content"]).decode()
        except (RuntimeError, ValueError, KeyError):
            pass  # The file diff still counts any registration with uncertain scope.

    def issue(self, number):
        return self.get(f"issues/{number}"), self.comments(number)

    def evaluate(self, n, expected=None, growth=False):
        pr = self.get(f"pulls/{n}")
        head = pr["head"]["sha"]
        if expected and head != expected:
            raise ns.Refused(f"#{n} changed since this check started.")
        files = self.pages(f"pulls/{n}/files")
        comments = self.comments(n)
        if len(files) != pr["changed_files"] or len(files) >= ns.LISTING_CAP:
            signals = []
            decision = Decision("needs-design", "GitHub returned an incomplete file list. Split the PR before design review.")
        else:
            signals = reasons(pr, files, growth, self.read_blob)
            decision = pull_decision(pr, signals, comments, self.reviewers, self.issue, files)
        fresh = self.get(f"pulls/{n}")
        if (fresh["head"]["sha"] != head or fresh["title"] != pr["title"]
                or fresh.get("body") != pr.get("body") or fresh["base"]["ref"] != pr["base"]["ref"]):
            raise ns.Refused(f"#{n} changed during design review.")
        return decision, pr, comments, signals

    def check(self, n, head, growth=False):
        decision, _, _, signals = self.evaluate(n, head, growth)
        if decision.blocked:
            raise ns.Refused(f"#{n} {decision.label} ({', '.join(signals) or 'design review'}). "
                             f"{decision.message} See {GUIDE}. Re-run failed jobs after approval.")
        print(f"#{n} design check passed. {decision.message}")


def claim_refusal(repo, issue, claimant):
    if issue["number"] == EXTRACTION_DESIGN:
        return "Keep the standing proposal open. Claim a separate issue for the individual move."
    api = Github(repo)
    comments = api.comments(issue["number"])
    if not proposal(issue) and not latest(comments, api.reviewers, {issue["user"]["id"]}):
        return None
    result = issue_decision(issue, comments, api.reviewers, claimant)
    if result.blocked:
        return f"Design approval is required before claiming. {result.message} See {GUIDE}."
    return None


def main():
    api = Github(os.environ["REPO"])
    try:
        api.check(int(os.environ["PR_NUMBER"]), os.environ["HEAD_SHA"], os.environ.get("API_GROWTH") == "true")
    except ns.Refused as error:
        sys.exit(str(error))


if __name__ == "__main__":
    main()
