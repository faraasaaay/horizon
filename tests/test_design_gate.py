"""Design decisions from GitHub event data. No live GitHub or reviewer calls."""
import base64
import json
import unittest
from datetime import datetime, timedelta, timezone
from unittest import mock

from tests.test_ci_concurrency import ROOT, yaml
from tools.ci import design_gate as gate, design_note, surface_report

REVIEWERS = {8, 9, 10}
ISSUE = {"number": 17, "user": {"id": 8}, "title": "Design: sample terrain", "state": "open",
         "body": "\r\n\r\n".join(f"### {q}\r\n\r\nAn answer" for q in gate.QUESTIONS)}
PR = {"number": 18, "user": {"id": 9}, "title": "feature: expose a sample", "body": "Design: #17\r\n",
      "base": {"ref": "main"}, "draft": False, "head": {"sha": "a" * 40}, "changed_files": 1, "state": "open"}


def comment(body, author=10, kind="User"):
    return {"body": body, "user": {"id": author, "type": kind}, "created_at": "t0", "updated_at": "t0"}


def approve(decision, author=10):
    return comment("/design approve " + decision.token, author)


def file(path, patch, status="modified"):
    return {"filename": path, "patch": patch, "status": status}


class DetectionTests(unittest.TestCase):
    def test_issue_form_can_be_approved_and_placeholders_do_not_count(self):
        form = yaml.safe_load((ROOT / ".github/ISSUE_TEMPLATE/design.yml").read_text())
        body = "\n".join(f"### {field['attributes']['label']}\nSample" for field in form["body"]
                         if field["type"] == "textarea")
        self.assertTrue(gate.proposal({"body": body}))
        self.assertFalse(gate.missing(body))
        self.assertEqual(gate.missing(body.replace("Sample", "<!-- pending -->", 1)), ["Limitation"])
        self.assertEqual(gate.missing(body.replace("Sample", "_No response_", 1)), ["Limitation"])

    def test_surface_additions_even_in_fix_prs_and_new_wire_calls(self):
        old = {"items": [{"id": "type:Old"}]}
        after = surface_report.api_keys([old, {"id": "hook:new"}], {"calls": [{"key": "Host::view"}]})
        self.assertEqual(after - surface_report.api_keys(old, {}), {("item", "hook:new"), ("call", "Host::view")})
        self.assertTrue(gate.reasons({"title": "fix: narrow change"}, [], growth=True))

    def test_non_vanilla_features_and_new_platform_declarations(self):
        for path, patch in [
            ("crates/horizon-mod-vocab/src/host/levels.rs", "+    fn bulk_sample("),
            ("crates/horizon-mod-vocab/src/hooks/x.rs", "+    #[hook("),
            ("crates/horizon-mod-vocab/src/world.rs", "+pub struct Motion {"),
            ("crates/horizon-mod-vocab/src/wire/wire_handlers.rs", '+handler!(dyn Motor, "Motor");'),
            ("crates/horizon-mod-api-gen/src/capability_providers.rs", '+  ("Block", "Motor", 3),'),
            ("tools/layers.json", '+   "horizon-example": "platform",'),
            ("crates/horizon-client/src/game/modding/view.rs", "+pub(super) fn draw() {"),
        ]:
            with self.subTest(path=path):
                self.assertTrue(gate.reasons({"title": "fix: misc"}, [file(path, patch, "added")]))
        self.assertTrue(gate.reasons(PR, [file("crates/horizon-client/src/game.rs", "+do_something();")]))

    def test_custom_key_without_a_wire_change_gets_the_narrow_review(self):
        new = file("crates/horizon-mod-vocab/src/kinetic.rs", "+pub const KINETIC: CapabilityKey<dyn Motor> =")
        self.assertIn("capability or wire contract", gate.reasons({"title": "fix: power"}, [new]))

    def test_bundled_mod_needs_design_even_without_a_feature_label_or_sdk_growth(self):
        manifest = "extras/mods/map/horizon-mod.toml"
        official = "crates/horizon-official/src/lib.rs"
        host = "crates/horizon-mod-host/src/loading.rs"
        pr = dict(PR, title="refactor: move the provider", body="## Kind\n- [x] bug", labels=[{"name": "bug"}])
        for change in [
            file(manifest, None, "added"),
            dict(file(manifest, None, "renamed"), previous_filename="docs/examples/map/horizon-mod.toml", changes=0),
            file(manifest, '-id = "old"\n+id = "new"'),
            file(manifest, "+builtin = true"),
            file(manifest, '-id = "old"\n+"id" = "new"'),
            file(manifest, "-builtin = false\n+'builtin' = true"),
            file(official, "+    horizon_game::register_builtin_mod(map::BUILTIN);"),
            file(official, "     horizon_game::register_builtin_mod(\n-    old::BUILTIN,\n+    map::BUILTIN,\n     );"),
            file(official, "+    horizon_game::BuiltinMod {"),
            file(official, "+        manifest_toml: horizon_map::MANIFEST_TOML,"),
            file(official, "+    &horizon_map::game::HOOKS,"),
            file(official, "+    hooks::register(&map::HOOKS)?;"),
            file(official, "+    horizon_mod_host::register_builtin(map::BUILTIN);"),
            dict(file(official, "+    // more providers"), additions=5),
            dict(file(official, None, "renamed"), previous_filename="tests/map.rs", changes=0, additions=0),
            file(host, "+const RULES: &[BuiltinMod] = &[BuiltinMod {"),
            file(host, "+    manifest_toml: horizon_farms::MANIFEST_TOML,"),
            file(host, None),
        ]:
            with self.subTest(change=change):
                signals = gate.reasons(pr, [change])
                self.assertIn("new bundled provider", signals)
                self.assertEqual(gate.pull_decision(pr, signals, [], REVIEWERS, None).label, "needs-design")

    def test_only_moves_within_the_same_host_cancel_a_registration(self):
        registration = "    manifest_toml: horizon_map::MANIFEST_TOML,"
        added = file("crates/horizon-official/src/client.rs", "+" + registration, "added")
        for old, needs_design in [
            ("crates/horizon-official/src/lib.rs", False),
            ("crates/horizon-official/src/tests.rs", True),
            ("crates/horizon-mod-host/src/loading.rs", True),
        ]:
            removed = file(old, "-" + registration, "removed")
            self.assertEqual(bool(gate.reasons({}, [added, removed])), needs_design, old)

    def test_bundled_mod_maintenance_and_examples_do_not_require_a_new_design(self):
        manifest = "extras/mods/inventory/horizon-mod.toml"
        official = "crates/horizon-official/src/lib.rs"
        for change in [
            file(manifest, '-version = "1"\n+version = "2"'),
            file(manifest, '-id = "inventory"\n+id="inventory" # unchanged'),
            file(manifest, "-id = 'inventory'\n+\"id\" = \"inventory\""),
            file(manifest, None, "removed"),
            dict(file(manifest, None, "renamed"), previous_filename="extras/mods/old/horizon-mod.toml", changes=0),
            file("extras/mods/inventory/src/lib.rs", "+fn fix_sorting() {}"),
            file("extras/mods/inventory/tests/data/horizon-mod.toml", "+builtin = true", "added"),
            file("docs/examples/map/horizon-mod.toml", "+builtin = true", "added"),
            file("crates/horizon-official/src/tests.rs", "+    register_builtin_mod(sample);", "added"),
            file(official, "+    // Called after register_builtin_mod(builtin)."),
            file(official, "+#[cfg(test)]\n+mod tests {\n+    fn check() {\n"
                           "+        horizon_game::register_builtin_mod(map::BUILTIN);\n+    }\n+}"),
            file(official, "+use horizon_game::BuiltinMod;\n"
                           "-    horizon_game::register_builtin_mod(horizon_game::BuiltinMod {\n"
                           "+    horizon_game::register_builtin_mod(BuiltinMod {\n"
                           "         built: horizon_inventory::BUILT,"),
            file(official, "-    &horizon_inventory::HOOKS,\n+        &horizon_inventory::HOOKS, // before HUD"),
            file(official, "-    horizon_game::register_builtin_mod(map::BUILTIN);"),
            dict(file(official, None), additions=0, deletions=7000),
        ]:
            self.assertFalse(gate.reasons({"title": "fix: maintain inventory"}, [change]), change)

    def test_inline_tests_do_not_hide_a_new_production_registration(self):
        test = "+#[cfg(test)]\n+mod tests {\n+    fn runs() {}\n+}\n"
        registration = "+    horizon_game::register_builtin_mod(map::BUILTIN);"
        for separator in ["", "@@ -52,2 +56,3 @@ fn register() {\n"]:
            change = file("crates/horizon-official/src/lib.rs", test + separator + registration)
            self.assertIn("new bundled provider", gate.reasons({}, [change]))
        change = file("crates/horizon-official/src/lib.rs", "-#[cfg(test)]\n mod sample {\n"
                      "     fn init() { register_builtin_mod(map::BUILTIN); }\n }")
        self.assertIn("new bundled provider", gate.reasons({}, [change]))

    def test_partial_hunk_in_test_module_uses_the_matching_blob(self):
        registration = "        register_builtin_mod(map::BUILTIN);"
        head = ["#[cfg(test)]", "mod tests {", "    fn check() {", registration, "    }", "}", ""]
        change = dict(file("crates/horizon-official/src/lib.rs", "@@ -3,2 +3,3 @@\n     fn check() {\n+"
                           + registration + "\n     }"), sha="1" * 40, additions=1)
        api = gate.Github("example/repo")
        pr = dict(PR, title="bug: change a test", body="")
        api.comments = lambda n: []
        api.pages = lambda path: [change]
        api.get = lambda path: pr if path == "pulls/18" else {
            "encoding": "base64", "content": base64.b64encode("\n".join(head).encode()).decode()}
        self.assertFalse(api.evaluate(18)[0].blocked)
        head[0] = "// Production"
        self.assertTrue(api.evaluate(18)[0].blocked)
        head[0] = "#[cfg(test)]"
        head[3] = "        unrelated();"
        self.assertTrue(api.evaluate(18)[0].blocked)

    def test_ordinary_fixes_parity_tests_docs_and_moves_pass(self):
        for files in [
            [file("crates/horizon-mod-vocab/src/host/levels.rs", "+    return Some(1);")],
            [file("crates/horizon-client/src/game.rs", "+    fn vanilla() {}")],
            [file("crates/horizon-client/src/game/modding/old.rs", "-fn run() {}"),
             file("crates/horizon-client/src/game/modding/new.rs", "+fn run() {}", "added")],
            [file("crates/horizon-mod-vocab/src/tests.rs", "+pub struct Fixture;")],
            [file("crates/horizon-client-render/src/gfx/draw_frame/native_prepass.rs", "+pub struct Frame;", "added")],
        ]:
            self.assertFalse(gate.reasons({"title": "parity: fix vanilla"}, files), files)
        self.assertFalse(gate.reasons(PR, [file("docs/feature.md", "+description")]))

    def test_a_file_moved_unchanged_inside_its_crate_adds_nothing(self):
        def move(old, new, **fields):
            # GitHub's file list has no `patch` for it.
            return {"filename": new, "previous_filename": old, "status": "renamed", "changes": 0, **fields}

        vocab, game = "crates/horizon-mod-vocab/src/", "crates/horizon-client/src/game/"
        for files in [
            [move(vocab + "host/levels.rs", vocab + "host/world/levels.rs")],
            [move(vocab + "wire/handlers.rs", vocab + "wire/server/handlers.rs")],
            [move(game + "chat.rs", game + "interface/chat.rs")],
        ]:
            self.assertFalse(gate.reasons(PR, files), files)
        # A file that comes from outside the SDK or from a test, or whose patch is too long to list.
        for file_ in [
            move(game + "motion.rs", vocab + "motion.rs"),
            move(vocab + "tests/motion.rs", vocab + "motion.rs"),
            move(vocab + "host/levels.rs", vocab + "host/world/levels.rs", changes=9000),
        ]:
            self.assertIn("mod API declaration", gate.reasons({"title": "fix: misc"}, [file_]), file_)

    def test_feature_label_and_kind_checkbox_override_stale_title(self):
        files = [file("crates/horizon-client/src/game.rs", "+    run();")]
        parity = dict(PR, body="## Kind\n- [x] parity\n")
        self.assertFalse(gate.reasons(parity, files))
        manual = dict(PR, title="new option", body="", labels=[{"name": "extra"}])
        self.assertIn("new game feature", gate.reasons(manual, files))

    def test_launcher_feature_with_shared_icons_and_game_formatting_is_not_gameplay(self):
        pr = {"title": "feature(launcher): accessible switches"}
        files = [file("launcher/src/main.rs", "+draw();"),
                 file("crates/horizon-theme/src/lib.rs", '+    "settings-02",'),
                 file("crates/horizon-mod-package/src/lib.rs", "+#[cfg(unix)]"),
                 file("crates/horizon-client/src/game/interface/chat.rs", "-self.ui\n-    .chat.draw();\n+self.ui.chat.draw();")]
        self.assertFalse(gate.reasons(pr, files))
        files.append(file("crates/horizon-client/src/game.rs", "+simulate_farms();"))
        self.assertIn("new game feature", gate.reasons(pr, files))

    def test_generator_helper_is_not_an_sdk_declaration(self):
        files = [file("crates/horizon-mod-api-gen/src/functions.rs", "+pub use mod_surface::target::key;")]
        self.assertFalse(gate.reasons({"title": "bug(mods): resolve a mixin target"}, files))
        self.assertTrue(gate.reasons({}, files, growth=True))


def extraction_file(path, patch, status="modified"):
    return dict(file(path, patch, status), additions=sum(s.startswith("+") for s in patch.splitlines()),
                deletions=sum(s.startswith("-") for s in patch.splitlines()))


@mock.patch.object(gate.ns, "COUNCIL_IDS", frozenset({8, 9, 10}))
class StandingExtractions(unittest.TestCase):
    root = "extras/mods/reconnect/"
    source = "crates/horizon-client/src/reconnect.rs"
    official = "crates/horizon-official/src/lib.rs"
    manifest = ('+id = "horizon_reconnect"\n+side = "client"\n+builtin = true\n+default_enabled = true\n'
                '+capabilities = ["registries"]')
    moved = "+pub struct Tracker {\n+}\n+pub const DELAYS: [u64; 1] = [5];"
    tests = "+#[test]\n+fn disabled() { assert!(retry().is_none()); }"
    registration = ("+    horizon_game::BuiltinMod {\n+        built: horizon_reconnect::BUILT,\n"
                    "+        manifest_toml: horizon_reconnect::MANIFEST_TOML,\n"
                    "+        entry: horizon_reconnect::entry,\n+    },")

    def setUp(self):
        self.issue = dict(ISSUE, number=32584)
        self.pr = dict(PR, title="extra(client): move retries", body="Design: #32584")
        self.reviewers = REVIEWERS | {11}  # 11 is trusted but not on council.
        self.design = gate.issue_decision(self.issue, [], self.reviewers)
        self.votes = [approve(self.design)]
        self.changes = {
            self.root + "horizon-mod.toml": (self.manifest, "added"),
            self.root + "Cargo.toml": ('+[package]\n+name = "horizon-reconnect"', "added"),
            self.root + "src/lib.rs": (self.moved + "\n" + self.tests, "added"),
            self.source: ("-pub struct Tracker {\n-}\n-pub const DELAYS: [u64; 1] = [5];", "modified"),
            self.official: (self.registration, "modified"),
            "tools/layers.json": ('+    "horizon-reconnect": "horizon",', "modified"),
        }

    def evaluate(self, comments=(), growth=False):
        files = [extraction_file(path, *change) for path, change in self.changes.items()]
        api = gate.Github("example/repo")
        api.reviewers = self.reviewers
        api.get = lambda path: dict(self.pr, changed_files=len(files))
        api.pages = lambda path: files
        api.comments = lambda n: list(comments)
        api.issue = lambda n: (self.issue, self.votes)
        return api.evaluate(18, growth=growth)[0]

    def test_one_independent_council_decision_covers_later_qualifying_pushes(self):
        self.assertEqual(self.evaluate().label, "design-approved")
        self.pr["head"] = {"sha": "b" * 40}
        self.assertFalse(self.evaluate().blocked)
        for author in (8, 9, 11):
            self.votes = [approve(self.design, author)]
            self.assertTrue(self.evaluate().blocked)
        self.votes = [approve(self.design)]
        self.issue["body"] += " broader proposal"
        self.assertTrue(self.evaluate().blocked)
        self.votes = [approve(gate.issue_decision(self.issue, [], self.reviewers))]
        self.issue["state"] = "closed"
        self.assertTrue(self.evaluate().blocked)
        self.assertTrue(gate.claim_refusal("example/repo", self.issue, 9))

    def test_holds_and_redirects_stop_coverage_even_for_the_reviewers_own_move(self):
        for veto in [comment("/design hold", 9), comment("/design mod", 11),
                     dict(approve(self.design), updated_at="t1")]:
            self.votes = [approve(self.design), veto, approve(self.design, 11)]
            self.assertTrue(self.evaluate().blocked)
        self.votes = [approve(self.design)]
        held = [comment("/design hold", 11)]
        decision = self.evaluate(held)
        self.assertTrue(decision.blocked)
        self.assertEqual(self.evaluate([comment("/design mod")]).label, "belongs-in-mod")
        self.assertTrue(self.evaluate(held + [approve(decision, 9)]).blocked)
        restored = held + [approve(decision, 11)]
        self.pr["head"] = {"sha": "b" * 40}
        self.assertFalse(self.evaluate(restored).blocked)
        self.assertTrue(self.evaluate(restored, growth=True).blocked)

    def test_inventory_can_move_into_a_table_alongside_the_reconnect_adapter(self):
        registration = self.registration.replace(
            "+        entry: horizon_reconnect::entry,",
            "+        entry: || {\n"
            "+            if let Err(e) = hooks::disconnect::register(&horizon_reconnect::HOOKS) {\n"
            '+                log::warn!("Reconnect failed: {e}");\n'
            "+            }\n+            horizon_reconnect::entry()\n+        },")
        patch = ("-    horizon_game::register_builtin_mod(horizon_game::BuiltinMod {\n"
                 "+    horizon_game::BuiltinMod {\n"
                 "         built: horizon_inventory::BUILT,\n"
                 "         manifest_toml: horizon_inventory::MANIFEST_TOML,\n"
                 "         entry: horizon_inventory::entry,\n"
                 "-    });\n+    },\n" + registration + "\n"
                 "+    for builtin in CLIENT_MODS {\n+        horizon_game::register_builtin_mod(builtin);\n+    }\n"
                 "+#[cfg(test)]\n+mod tests {\n+    use super::*;\n+    fn check() { assert!(enabled()); }\n+}")
        self.changes[self.official] = (patch, "modified")
        self.assertFalse(self.evaluate().blocked)
        self.changes[self.official] = (patch + "\n+    hooks::register(&other::HOOKS);", "modified")
        self.assertTrue(self.evaluate().blocked)

    def test_extra_registration_through_an_alias_needs_its_own_design(self):
        for alias in ("+use horizon_platform::hooks::register as register_extra;",
                      "+use horizon_platform::hooks::{self, register as register_extra};",
                      " use horizon_platform::hooks::register as register_extra;"):
            patch = (alias + "\n" + self.registration + "\n pub fn register() {\n"
                     "+    let _ = register_extra(&ADDITIONAL);\n }")
            with self.subTest(alias=alias):
                self.changes[self.official] = (patch, "modified")
                self.assertEqual(self.evaluate().label, "needs-design")

    def test_only_production_declarations_can_prove_a_move(self):
        lib = self.root + "src/lib.rs"
        for source in [
            self.moved.replace("+pub ", "+#[cfg(test)]\n+pub "),
            "+#[cfg(\n+    test\n+)]\n+#[derive(Default)]\n" + self.moved,
            "+#![cfg(test)]\n" + self.moved,
            "+#[test]\n+fn example() {\n" + self.moved.replace("+", "+    ") + "\n+}",
        ]:
            with self.subTest(source=source):
                self.changes[lib] = (source + "\n" + self.tests, "added")
                self.assertEqual(self.evaluate().label, "needs-design")

    def test_a_separate_module_must_ship_in_the_mod(self):
        self.changes[self.root + "src/tracker.rs"] = (self.moved, "added")
        for declaration, expected in [("+mod tracker;", "design-approved"),
                                      ("+#[cfg(test)]\n+mod tracker;", "needs-design"),
                                      ("+// No tracker module", "needs-design")]:
            with self.subTest(declaration=declaration):
                self.changes[self.root + "src/lib.rs"] = (declaration + "\n" + self.tests, "added")
                self.assertEqual(self.evaluate().label, expected)

    def test_link_does_not_authorize_unrelated_changes_or_extra_contracts(self):
        self.assertTrue(self.evaluate(growth=True).blocked)
        for path, patch in [
            ("crates/horizon-mod-vocab/src/lib.rs", "+pub struct NewApi;"),
            ("crates/horizon-protocol/src/lib.rs", "+fn send() {}"),
            ("crates/horizon-server/src/lib.rs", "+fn combat() {}"),
            ("extras/mods/other/horizon-mod.toml", '+id = "other"'),
            ("tools/ci/design_gate.py", "+pass"),
            ("tools/layers.json", '+    "horizon-other": "platform",'),
            ("crates/horizon-hooks/src/lib.rs", "+#[host_call]"),
            ("crates/horizon-hooks/src/lib.rs", "+pub trait NewGeneralHook {}"),
            ("crates/horizon-platform/src/lib.rs", "+pub fn new_host_call() {}"),
            ("crates/horizon-client-render/src/extras.rs", "+pub new_setting: bool,"),
            ("crates/horizon-hooks/src/disconnect.rs", "+#[horizon_mod_api_macros::replaceable]"),
            (self.official, self.registration + "\n+register_builtin_mod(other::BUILTIN);"),
            (self.official, self.registration.replace("horizon_reconnect", "other")),
        ]:
            with self.subTest(path=path, patch=patch), mock.patch.dict(self.changes, {path: (patch, "modified")}):
                decision = self.evaluate()
                self.assertTrue(decision.blocked)
                self.assertFalse(decision.token)
        self.pr["labels"] = [{"name": "feature"}]
        self.assertTrue(self.evaluate().blocked)

    def test_requires_an_actual_move_and_a_matching_new_client_mod(self):
        for change in [
            {self.source: ("-// unrelated cleanup", "modified")},
            {self.source: ("-pub struct Tracker {\n-pub const DELAYS: usize = 0;", "renamed")},
            {self.root + "src/lib.rs": (self.moved, "added")},
            {self.root + "src/lib.rs": ("+// struct Tracker and const DELAYS\n" + self.tests, "added")},
            {self.root + "src/lib.rs": ("+#[cfg(test)]\n+mod tests {\n" + self.moved.replace("+", "+    ")
                                        + "\n" + self.tests + "\n+}", "added")},
            {self.root + "horizon-mod.toml": (self.manifest, "modified")},
            {self.root + "horizon-mod.toml": (self.manifest.replace("client", "server"), "added")},
            {self.root + "horizon-mod.toml": (self.manifest.replace("horizon_reconnect", "other"), "added")},
            {self.root + "horizon-mod.toml": (self.manifest.replace("true", "false"), "added")},
            {self.root + "horizon-mod.toml": (self.manifest + "\n+bad =", "added")},
            {self.root + "Cargo.toml": ('+package.name = "other"', "added")},
        ]:
            with self.subTest(change=change), mock.patch.dict(self.changes, change):
                self.assertTrue(self.evaluate().blocked)

    def test_partial_file_patch_cannot_confirm_an_extraction(self):
        files = [extraction_file(path, *change) for path, change in self.changes.items()]
        files[0]["additions"] += 1
        decision = gate.pull_decision(self.pr, gate.reasons(self.pr, files), [], self.reviewers,
                                      lambda n: (self.issue, self.votes), files)
        self.assertTrue(decision.blocked)


class Decisions(unittest.TestCase):
    def setUp(self):
        self.issue = gate.issue_decision(ISSUE, [], REVIEWERS)
        self.discussion = [approve(self.issue)]
        self.scope = self.review()

    def review(self, comments=(), pr=PR, issue=ISSUE):
        return gate.pull_decision(pr, ["mod API declaration"], comments, REVIEWERS,
                                  lambda n: (issue, self.discussion))

    def test_only_independent_reviewers_can_approve_the_issue_or_head(self):
        self.assertTrue(self.scope.blocked)
        self.assertEqual(self.review([approve(self.scope)]).label, "design-approved")
        for user in (8, 9, 11):
            self.discussion = [approve(self.issue, user)]
            self.assertFalse(self.review().token)
        self.discussion = [approve(self.issue)]
        self.assertTrue(self.review([approve(self.scope, 9)]).blocked)
        self.assertTrue(self.review([approve(self.issue)]).blocked)

    def test_edited_bot_and_quoted_decisions_are_ignored(self):
        command = approve(self.scope)
        for c in [dict(command, updated_at="t1"), comment(command["body"], kind="Bot"),
                  comment("🤖 Agent: " + command["body"]), comment("> " + command["body"]),
                  comment(command["body"] + "\nextra")]:
            self.assertTrue(self.review([c]).blocked)

    def test_revision_and_revocation(self):
        approved = [approve(self.scope)]
        self.assertTrue(self.review(approved, pr=dict(PR, head={"sha": "b" * 40})).blocked)
        self.assertTrue(self.review(approved, pr=dict(PR, number=19)).blocked)
        self.assertTrue(self.review(approved, issue=dict(ISSUE, state="closed")).blocked)
        self.assertTrue(self.review(approved, issue=dict(ISSUE, pull_request={})).blocked)
        changed = dict(ISSUE, body=ISSUE["body"] + " and a solver")
        self.assertTrue(self.review(approved, issue=changed).blocked)
        self.discussion.append(approve(gate.issue_decision(changed, [], REVIEWERS)))
        self.assertTrue(self.review(approved, issue=changed).blocked)
        self.discussion.append(comment("/design mod"))
        self.assertEqual(self.review(approved).label, "belongs-in-mod")

    def test_edited_decision_never_revives_a_previous_approval(self):
        approval = approve(self.scope)
        for text in ["/design hold", "/design mod", approval["body"]]:
            history = [approval, dict(comment(text), updated_at="t1")]
            self.assertTrue(self.review(history).blocked)
            self.assertFalse(self.review(history + [approval]).blocked)
        for text in ["/design check", "Updated measurements"]:
            self.assertFalse(self.review([approval, dict(comment(text), updated_at="t1")]).blocked)

    def test_no_link_ambiguous_link_or_approval_label_cannot_authorize(self):
        for body in ["", "<!-- Design: #17 -->", "Design: #17\nDesign: #2"]:
            pr = dict(PR, body=body, labels=[{"name": "design-approved"}])
            self.assertTrue(self.review([approve(self.scope)], pr=pr).blocked)
        self.assertTrue(self.review([approve(self.scope), comment("/design hold")]).blocked)
        self.assertFalse(gate.pull_decision(dict(PR, body=""), [], [], REVIEWERS, None).blocked)
        self.assertTrue(gate.pull_decision(dict(PR, body=""), [], [comment("/design hold")], REVIEWERS, None).blocked)

    def test_a_reviewer_losing_their_grant_stops_authorizing_design(self):
        paused = mock.Mock(paused=True, members={10: "reviewer"})
        with mock.patch.object(gate.ns, "read_council", return_value=frozenset({7})), \
                mock.patch.object(gate.ns, "read_reviewers", return_value=paused):
            api = gate.Github("example/repo")
            self.assertTrue(gate.issue_decision(ISSUE, self.discussion, api.reviewers).blocked)
            self.assertFalse(gate.issue_decision(ISSUE, [approve(self.issue, 7)], api.reviewers).blocked)

    def test_stale_labels_clear_after_removing_the_feature_but_explicit_holds_still_apply(self):
        pr = dict(PR, body="", labels=[{"name": "needs-design"}, {"name": design_note.REVIEW}])
        decision = gate.pull_decision(pr, [], [], REVIEWERS, None)
        self.assertFalse(decision.blocked)
        self.assertTrue(gate.pull_decision(pr, [], [comment("/design hold")], REVIEWERS, None).blocked)
        api = mock.Mock(repo="example/repo")
        api.evaluate.return_value = (decision, pr, [], [])
        with mock.patch.object(gate.pr_labels, "Api") as labels:
            design_note.publish(api, {"pull_request": pr}, "budgeted")
            labels.return_value.remove.assert_called_once_with(18, "needs-design")
            labels.return_value.add.assert_not_called()

    def test_incomplete_files_changed_head_or_missing_usage_information(self):
        api = gate.Github("example/repo")
        api.pages = lambda path: []
        api.get = lambda path: PR
        with self.assertRaisesRegex(gate.ns.Refused, "incomplete"):
            api.check(18, PR["head"]["sha"])
        with self.assertRaisesRegex(gate.ns.Refused, "changed"):
            api.check(18, "b" * 40)
        api.get = lambda path: dict(PR, title="fix: x", body="", changed_files=0)
        with self.assertRaisesRegex(gate.ns.Refused, "new public SDK"):
            api.check(18, PR["head"]["sha"], growth=True)

    def test_incomplete_file_list_replaces_stale_approval_and_refuses_merge(self):
        api = gate.Github("example/repo")
        pr = dict(PR, labels=[{"name": "design-approved"}], changed_files=gate.ns.LISTING_CAP)
        api.get = lambda path: pr
        api.pages = lambda path: [{}] * gate.ns.LISTING_CAP
        api.comments = lambda n: [{"id": 7, "body": gate.MARK, "user": {"id": gate.ACTIONS_ID}}]
        with mock.patch.object(gate.pr_labels, "Api") as labels, mock.patch.object(gate.ns, "gh") as gh:
            labels.return_value.existing_labels.return_value = set(gate.LABELS)
            design_note.publish(api, {"pull_request": pr}, "budgeted")
            labels.return_value.add.assert_called_once_with(18, ["needs-design"])
            labels.return_value.remove.assert_called_once_with(18, "design-approved")
            self.assertIn("repos/example/repo/issues/comments/7", gh.call_args.args)
            self.assertIn("incomplete file list", gh.call_args.args[-1])
        with self.assertRaisesRegex(gate.ns.Refused, "incomplete file list"):
            api.check(18, pr["head"]["sha"])

    def test_greptile_scope_is_opt_in_and_does_not_repeat_on_push(self):
        ask = design_note.request_review
        wire = ["capability or wire contract"]
        self.assertFalse(ask(PR, wire, self.scope, ""))
        self.assertFalse(ask(PR, wire, gate.Decision("needs-design"), "mod-api"))
        self.assertFalse(ask(dict(PR, draft=True), wire, self.scope, "mod-api"))
        self.assertFalse(ask(PR, ["new game feature"], self.scope, "mod-api"))
        self.assertFalse(ask(PR, ["mod API declaration"], self.scope, "capabilities"))
        self.assertTrue(ask(PR, ["mod API declaration"], self.scope, "mod-api"))
        self.assertTrue(ask(PR, wire, self.scope, "capabilities"))
        self.assertTrue(ask(PR, ["new game feature"], self.scope, "budgeted"))
        self.assertFalse(ask(dict(PR, state="closed"), wire, self.scope, "budgeted"))
        self.assertFalse(ask(dict(PR, base={"ref": "release"}), wire, self.scope, "budgeted"))
        self.assertFalse(ask(PR, wire, gate.Decision("needs-design"), "budgeted"))
        self.assertFalse(ask(dict(PR, labels=[{"name": design_note.REVIEW}]), wire, self.scope, "mod-api"))

    def test_budget_across_pages_prioritizes_wire_then_sdk_then_other_features(self):
        now = datetime(2026, 12, 31, tzinfo=timezone.utc)

        def permits(signal, count, days=1):
            def page(*args):
                offset = int(args[-1].split("=")[1]) if args[-1].startswith("after=") else 0
                stamp = (now - timedelta(days=days)).isoformat()
                data = {"nodes": [{"updatedAt": stamp}] * min(100, count - offset),
                        "pageInfo": {"hasNextPage": count > offset + 100, "endCursor": str(offset + 100)}}
                return json.dumps({"data": {"repository": {"pullRequests": data}}})

            with mock.patch.object(gate.ns, "gh", side_effect=page):
                return design_note.within_budget("example/repo", [signal], now)

        self.assertTrue(permits("new game feature", 119))
        self.assertFalse(permits("new game feature", 120))
        self.assertTrue(permits("new game feature", 120, days=7))
        self.assertTrue(permits("mod API declaration", 579))
        self.assertFalse(permits("mod API declaration", 580))
        self.assertTrue(permits("capability or wire contract", 619))
        self.assertFalse(permits("capability or wire contract", 620))
        self.assertTrue(permits("capability or wire contract", 620, days=31))

    def test_queued_review_rechecks_approval_and_never_labels_when_budget_is_unavailable(self):
        api = mock.Mock(repo="example/repo")
        for decision, budget in [(gate.Decision("needs-design"), True), (self.scope, False)]:
            api.evaluate.return_value = (decision, PR, [], ["mod API declaration"])
            with mock.patch.object(design_note, "within_budget", return_value=budget), \
                    mock.patch.object(gate.pr_labels, "Api") as labels:
                design_note.review(api, {"pull_request": PR}, "budgeted")
                labels.return_value.add.assert_not_called()

    def test_note_and_labels_change_in_place_and_preserve_unrelated_labels(self):
        api = mock.Mock(repo="example/repo")
        pr = dict(PR, labels=[{"name": "needs-design"}, {"name": "feature"}])
        comments = [{"id": 7, "body": gate.MARK, "user": {"id": gate.ACTIONS_ID}}]
        api.evaluate.return_value = (self.review([approve(self.scope)]), pr, comments, [])
        with mock.patch.object(gate.pr_labels, "Api") as labels, mock.patch.object(gate.ns, "gh") as gh:
            labels.return_value.existing_labels.return_value = set(gate.LABELS)
            design_note.publish(api, {"pull_request": pr}, "")
            labels.return_value.add.assert_called_once_with(18, ["design-approved"])
            labels.return_value.remove.assert_called_once_with(18, "needs-design")
            self.assertIn("repos/example/repo/issues/comments/7", gh.call_args.args)
