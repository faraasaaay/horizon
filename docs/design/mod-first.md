# Mod-first design review

Start with the mod you would write today. If that works, ship it. If several mods would use the same
algorithm, share a Rust library. If they need to talk to each other, try a
[mod-defined capability](../modding/src/concepts/capabilities/own-capability.md). If a mod still
cannot do the job, propose the smallest reusable change that would let it.

Keep vanilla behavior, world authority, validation, efficient data access and rendering primitives in
Horizon. Keep domain rules, algorithms and presentation with the mods that choose them. An official
mod can ship with the game. Existing published contracts keep their [SDK guarantees](mod-api/direction.md#what-is-published-stays).

| Goal | Possible Horizon responsibility | Mod or shared library |
| --- | --- | --- |
| Connect rotating machines | Query neighbors in bulk and exchange capabilities | Gears, RPM, stress and network simulation |
| Recognize a multiblock | Read block states and tags consistently | Match patterns and find hollow shells |
| Browse recipes | Query recipes, draw slots and validate transfers on the server | Search, layout, paging and shortcuts |
| Show a minimap or PvP HUD | Cached terrain, textures, confirmed hits and HUD placement | Map presentation, combo and click counters |
| Run a distant farm | Load chunks and enforce global spawn limits | Decide where and when to simulate a player |
| Move a structure | Snapshot blocks and apply moves safely | Compute mass and inertia |

## Before implementation

Use the [design form](https://github.com/horizon-rust/horizon/issues/new?template=design.yml) for new public mod
API, hooks, host or wire contracts, platform crates, non-vanilla gameplay systems and built-in features that
could be mods. Bundling a mod with Horizon also needs review, even when it uses only the existing SDK.
For a move of an existing client extra, check [the standing design](#moving-an-existing-client-extra) first.
Explain why it should ship with the game, who enables it and what happens to existing settings and saves
if it is disabled. This applies at any size, even if the addition fixes a port. Ordinary fixes, vanilla parity,
internal optimizations, code moves, tests and docs that introduce none of these follow the normal process.

For an existing issue, use the same seven `###` headings. A short answer to each is enough.

1. **Limitation** — give an example a mod author or player can reproduce.
2. **Existing API** — identify the nearest alternatives and the gap.
3. **Mod or library** — explain what a native mod, shared library or custom capability can own.
4. **Smallest primitive** — spell out the proposed interface and what stays outside Horizon.
5. **Other uses** — give independent examples if available. A concrete gap can justify a first user.
6. **Compatibility** — identify the obligations for existing mods, wire formats, settings and saves.
7. **Performance** — when performance is the reason, compare representative workloads with a mod or batched
   implementation. Include native and Wasm costs where relevant. Otherwise say performance is not the reason.

## Approval

1. Open a `Design:` or `mod API:` issue. Keep it open until the PR merges. The bot shows the missing answers
   or a command with the current revision. A council member or an active listed trusted reviewer reads the
   proposal and posts the exact `/design approve <revision>` command alone in a new comment. The reviewer
   must be independent of the issue author and the person taking the work. Wait for approval before `/claim`.
2. Include `Design: #123` on its own line in the PR description. Keep `Fixes #123` too when closing the issue.
   Record new public IDs and Wasm calls in the [lifecycle catalog](mod-api/lifecycle.md).
   Large changes can use the same issue for [the spec](../../CONTRIBUTING.md#large-pull-requests).
3. A reviewer compares the actual diff to the approved scope and uses the **PR's** approval command on the PR.
   For SDK changes, check the [published mod comparison](../nightly-mod-check.md#before-merge) for
   affected packages, their dependents and gaps in coverage.
   The same independent reviewer can do both checks. A push requires a new scope check. A changed proposal
   needs approval on the issue again. After an issue decision, comment `/design check` on the PR to refresh
   its note. After approval, re-run failed jobs on the current head. No empty commit is necessary.
4. For a missed case or a change of plan, reviewers use `/design hold`. Use `/design mod` to redirect a feature.
   To reconsider a smaller proposal, update it and have a reviewer post `/design hold` to get the new
   approval command. Use a fresh comment for every decision. Leave earlier commands intact.
   An edited decision command puts the design on hold until a reviewer posts a fresh decision.
   Agents must leave these decisions to people.

### Moving an existing client extra

[The standing proposal](https://github.com/horizon-rust/horizon/issues/32584) covers four moves, one
per PR. It applies only while the issue is open and an independent council member has recorded the
council's decision using the bot's current approval command. The reviewer must be independent of
both authors. An edit to the proposal requires a fresh decision.

| Existing behavior | New bundled mod | Stays in Horizon |
| --- | --- | --- |
| Retry rules and timing | `horizon_reconnect` | Connection, countdown, cancellation and menu compatibility |
| Fullbright controls | `horizon_fullbright` | Lighting and multiplayer restrictions |
| Dynamic light source selection | `horizon_dynamic_lights` | Rendering, interpolation and world access |
| PvP counters | `horizon_pvp_hud` | Confirmed events, visibility rules and HUD layout |

1. Check the standing decision before starting. Claim a separate issue for the move. Keep #32584 open.
2. Put `Design: #32584` on its own line and use `Fixes` for the individual issue. Show what leaves the
   client, why any internal adapter is needed and how to disable and re-enable the mod.
3. Check published mod callers. Test a new install and an upgrade with existing settings, including
   explicit opt-outs. Preserve saves, bindings, per-player defaults and server restrictions. Show what
   happens if the provider is unavailable or a pack supplies its own mod list. Measure changes to hot paths.
4. The bot, required check and queue check the actual diff again on every revision. A qualifying move
   needs no additional PR design command. Normal technical review, proof, CI and code owners still apply.

The gate checks a fixed set of paths on the base branch, moved declarations, test changes, package
identity, client registration and other design signals. Keep moved code in the mod's crate root or a
direct module, before any conditional items or standalone tests. Put tests in a `#[cfg(test)]` module.
Keep official client edits to the registration and its approved adapter. New production imports or
other calls need separate review.

Reviewers still need to verify behavior and the size of the adapter.
Use `/design hold` on one PR to stop it or on #32584 to suspend all moves.
After a PR hold, the bot gives an independent reviewer a command to restore coverage for that move
and later qualifying pushes on that PR. A redirect with `/design mod` still takes precedence.

Split unrelated work out. New settings or gameplay, general host capabilities, SDK or wire changes,
platform crates, server behavior and bundling an archived mod such as Minimap need their own design.
If the gate cannot establish the move, use the ordinary process. Remove each entry from
`tools/ci/design_gate.py` after the move ships.

### Reading the labels

| Label | Next step |
| --- | --- |
| `needs-design` | Read the bot note. Fill in missing answers, link the proposal or get an independent decision. |
| `design-approved` | The current issue or PR revision has a design decision. Continue normal review and CI. |
| `belongs-in-mod` | Move the feature to a mod or library. A reviewer can reopen a narrower proposal with `/design hold`. |
| `architecture-review` | Greptile was requested separately. Its advice cannot grant or block approval. |

**Already open PRs** stay open. The rollout leaves existing claims and checks alone. The next edit,
push or `/design check` refreshes the note. The merge queue checks the current design even if the PR
passed CI before rollout. Unless the standing design covers the PR, reuse its existing issue, add
the seven answers and get both decisions before queueing. If a queue check failed, queue the PR again
after approval.

**Reviewers** should check whether an existing hook or a shared library already suffices and compare the
diff with the approved primitive. Use `/design hold` for a missed case, including a gameplay rule inside
an existing function. After a proposal edit, ask the contributor to refresh the PR with `/design check`.

The bot maintains one note and one decision label.
Approval comes from the current revision and the reviewer's numeric GitHub ID. A label, a PR checkbox,
a bot review or a copied command from another revision cannot grant approval. A paused trusted-reviewer
list leaves only council members eligible. Normal code review, proof requirements and CODEOWNERS still apply.

## What automation catches

The required `verify` check compares exported SDK IDs and host calls. In the merge queue it compares each
squash with its parent, so only the PR that adds a contract needs approval for it. The bot and queue also inspect
new declarations, wire handlers, platform entries in the layer map, built-in modules and game PRs marked
`feature` or `extra`. They read GitHub data using the base branch's policy. The queue checks each PR head
against live decisions again, including ordinary team merges. If an SDK addition surfaces only in CI, add
the design link to get the review note. A reviewer still needs to read the diff for gameplay policy hidden
inside an existing function.

A **new bundled provider** triggers review regardless of the PR title, kind or labels. The gate checks
for a new `extras/mods/<name>/horizon-mod.toml`, a new mod ID or enabling `builtin` in an existing
manifest. It also checks for new built-in registrations in `horizon-official` and `horizon-mod-host`,
so wiring up a previously added package gets its own scope check. A version bump, a fix inside an
existing mod or moving an unchanged registration within its crate does not trigger this rule.
If GitHub omits a patch needed to check a manifest or registration, the gate requests review.

### Optional second opinion

[Greptile](https://www.greptile.com/docs/code-review/greptile-config-reference) reviews PRs to main
with the `architecture-review` label. Its instructions ask for one concrete recommendation and a smaller
alternative where possible. Auto-approval and the status check are off. Its availability never decides a merge.

Set the repository variable `GREPTILE_ARCHITECTURE` to `budgeted` for Plus reviews on ready PRs with
approved proposals. The workflow requests at most 620 labelled reviews in 31 days. It reserves the last
40 for capabilities and wire contracts. Below 120 requests in the past week, it also reviews other
approved designs alongside mod API declarations and engine extension points. To narrow the scope, use
`mod-api` or `capabilities`. Clear the variable to stop automatic labelling.

The workflow counts open and closed PRs with the label by last update, so later activity can keep a
review in the count longer. Leave the label on across pushes. The budget estimates requests, not actual
billing. At three credits each, 620 reviews leave 140 of Horizon's 2,000 monthly OSS credits for manual
reviews and repeats when a labelled PR reopens or becomes ready again. Keep paid overflow disabled in
Greptile. A maintainer can add the label directly for a difficult case.
