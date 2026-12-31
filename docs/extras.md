# Horizon extras

Optional conveniences built into the client: fullbright, dynamic lights, your own name tag, hiding block-break particles, auto-reconnect,
Mouse Tweaks-style inventory controls, inventory sorting, a smooth chat and a music page.

Most extras start off. Chat message indicators are on, and a resource pack that replaces the vanilla
splashes also replaces modded splashes. Better Grass follows the resource pack by default.

Some options start on but only apply when you use their feature. These include smooth zoom,
zoom sensitivity adjustment, LOD zoom detail, clicks per second under keystrokes, splitscreen
player names, Mouse Tweaks wheel controls, hitbox eye and view lines, and HUD backgrounds and text shadows.

## Where they live

| Part | Code |
|---|---|
| Settings, parsing and saving | `crates/horizon-client-render/src/extras.rs` |
| FPS and click counters (for native mods) | `extras.rs` (pure logic, unit tested) |
| Dynamic lights: item glow, nearest sources | `crates/horizon-client-render/src/dynamic_light.rs` (unit tested), `game/interface/dynamic_lights.rs`, `terrain.wgsl` and `entity.wgsl` (`dynamic_block_light`) |
| HUD drawing (corner stacking) | `crates/horizon-client/src/extras_hud.rs` |
| Reconnect policy and backoff | `crates/horizon-client/src/reconnect.rs`, a hook on the engine's connection lifecycle (`horizon_hooks`: `connecting`, `joined`, `left`, `ended`), registered in `game/interface/player_hooks.rs`; the engine shows and runs the attempt it plans (`last_server.rs`, `game/world/world_session.rs`); `game/interface/extras/reconnect.rs` hands it the setting |
| Game glue (input hooks, per-frame update) | `crates/horizon-client/src/game/interface/extras.rs`; each extra's own glue in a child module, `game/interface/extras/` |
| Mouse Tweaks-style controls, sort buttons | `extras/mods/inventory/src/tweaks.rs`, `extras/mods/inventory/src/sorting.rs` (the built-in `horizon_inventory` mod) |
| Sort order and its clicks | `extras/mods/inventory/src/plan.rs` (pure, unit tested) |
| The music page's rows, and the pools it filters | `options_ui.rs` (`Page::Music`), `crates/horizon-client/src/music.rs` (`track_groups`, `MusicManager::set_off`), `sound_events.rs` (`sound_except`) |
| The settings page | `options_ui.rs` (`Page::Extras`): **Options → Horizon Settings... → Extras...**; fullbright, dynamic lights and hiding block-break particles are on the graphics screen's Quality page instead (`graphics_ui.rs`, **Options → Video Settings...**) |

The settings are grouped by extra, under a header each, one to a row, and the strip
under the list says what the row in focus or under the pointer does. An
extra's own settings (its key, corner, size...) are greyed out while its switch
is off (`Item::parent`).

`game.rs` only gets one-line hooks (key, wheel, mouse, frame, HUD), so the
extras stay out of the way of other input and options work.

## Options storage

`horizon-extras.txt` beside `options.txt`, in the same `key:value` format as
`horizon-graphics.txt`. `options.txt` is untouched, so a vanilla client can share
the folder. Unknown or broken lines fall back to the defaults.

Extras' keys (the sort key) are Horizon settings stored in that file and bound on
the Extras page, not in vanilla's Key Binds screen: Horizon has no Horizon category
in Controls, and adding one would put a non-vanilla mapping into `options.txt`.

## The extras

### Spyglass look at the poles (`spyglassPolarLook`, default off)
- Looking up or down with a spyglass, the two axes of the look no longer cross the
  screen at the same rate: a small yaw turn of `d` degrees moves the picture sideways
  by about `d·cos(pitch)` and rolls it around the centre by `d·sin(pitch)` (exactly
  `atan2(sin d·cos p, cos d)`), so near the poles the picture barely moves sideways
  while the roll grows. Vanilla turns both axes at the same rate, which is why the
  horizontal look slows down as the pitch climbs.
- On, a scoped first-person yaw is multiplied by `1/cos(pitch)`
  (`spyglass_polar_look::yaw_scale`), which puts the sideways motion back; the pitch
  keeps vanilla's rate (`degrees_per_count`).
- The factor is held at 8×, so it stops growing at 82.8°: at the pole itself `1/cos`
  would be an infinity, and the roll the turn adds grows with the factor, so a bounded
  factor keeps that roll bounded too (still noticeably faster than at the horizon).
- Off — the default — the turn is vanilla's, bit for bit. The switch stays on this
  client; the server sees the turns it makes like any other turn. The maintainer
  decides whether vanilla's slow horizontal look near the poles should ever stop being
  the default.

### Chunk pregeneration (`pregen`, default off)
- Makes `/pregen` available in single-player and hosted LAN worlds, with the existing cheat and
  permission checks. It does not start generation: run `/pregen start` explicitly.
- Saved with the other Extras settings and applied immediately; no launch argument or restart is
  needed. `--pregen` still enables it for the whole run. Dedicated servers use their own property.
- Turning it off hides the command without cancelling an existing task; turn it on again to manage
  that task, or cancel it first. See [pregeneration](pregeneration.md).
- A Horizon crate, `horizon-pregen`, registered by `horizon-official`: its switch per splitscreen
  player, its line in `horizon-extras.txt` (same key) and its row in the Extras page's World group.
  The engine keeps the command and asks `horizon_hooks::Hooks::pregen_command` when a world opens
  and after a setting changes; the plain executable offers `/pregen` only with `--pregen`.

### Fullbright (`fullbright`, default off)
- Displays blocks and entities with a fully bright lightmap, including in dark caves.
- Turning it off restores the normal lightmap using the current brightness,
  time of day and effects. The brightness slider keeps its normal range.
- Held off on another's server (#3823): a multiplayer server or another player's LAN world draws the normal
  lightmap and the graphics screen hides the row, while the saved choice stays for the next world. Single
  player, a LAN host, a splitscreen seat in P1's world and a replay keep it (`fullbright_held`,
  `game/interface/options.rs`).
- Its own key, `key.fullbright` (Controls, unbound by default, saved in `horizon-extras.txt` as
  `fullbrightKey`), toggles it in play; client mods read and set it through the host's `fullbright` and
  `set_fullbright` (area `client_options`). Both change nothing while it is held off.

### Dynamic lights (`dynamicLights`, default off)
- A light source held by a player or mob (main or off hand), dropped as an item, or an entity on
  fire lights the blocks, entities and hand around it, as dynamic-light mods do. Not
  in vanilla; the idea is ported, not a mod's code (issue #814).
- An item glows like its block's default state (`getLightEmission`): torches 14, lanterns,
  glowstone, sea lanterns and jack o'lanterns 15, soul torches 10, a redstone torch 7; a lava bucket
  15. An entity on fire gives 15.
- Client-only, at render time: the light engine, meshes, saves and other players never see it.
  Each frame the game picks the 16 sources nearest the camera (within 96 blocks,
  `dynamic_light::select`); terrain.wgsl and entity.wgsl raise each vertex's block light to the
  source's level minus its distance in blocks when that is brighter, then light it through the
  lightmap as usual. The light doesn't stop at walls.
- Off: nothing is gathered and the shaders' loop runs zero times (the count is 0), so it costs
  nothing measurable (numbers in the pull request, #814).

<a id="moved-to-native-mods"></a>

### Moved to mods

**FPS Counter**, **Keystrokes** and **Zoom** are official WebAssembly mods in
horizon-rust/horizon-mods, alongside Coordinates HUD. Players install their current packages from the launcher's
Mods page; they do not require a local native build. The original Minimap and Recipes projects are legacy and
archived, with ports tracked in [horizon-mods#1214](https://github.com/horizon-rust/horizon-mods/issues/1214)
([official mods](modding/src/start/installing.md#horizons-own-mods)). The game keeps
the hook points they use (`crates/horizon-client/src/game/native_hooks/`), and `horizon-extras.txt` keeps the old
keys and `movedToMods`. A port reads its extra's old keys once through the mod API's `official_extra_settings`
(the keys of each mod id are `MOVED_KEYS` in `crates/horizon-client-render/src/extras.rs`). The Extras page keeps a **Zoom** row: the mod's switch and Settings button when
it is available, else a note saying to install it from the Mods page.

**Replay Studio**, the replay editor (the recordings browser, timeline, free camera and camera paths), is the
official Replay Studio mod (horizon-rust/horizon-mods#3482). The game keeps what it builds on: recording, `.mcpr`
playback, `/studio record|replay`, and the mod API for both ([recording](modding/src/how-to/client/recording.md),
[replay playback](modding/src/how-to/client/replay-playback.md)). A camera path the built-in editor saved stays in
its recording and opens in the mod.

The game has no minimap of its own: a map mod draws one through the HUD hooks, its own dynamic textures and the
column reads of the mod API.

- All extras are hidden with F1 and drawn in the HUD layer: under screens, over
  the world, like vanilla's HUD. Extras in the top left corner give way to the
  debug screen (F3), which shows the FPS anyway.
- Corners stack: extras placed in the same corner stack downward (top corners)
  or upward (bottom corners) in the order mods add their panels. The top
  right corner starts below the status effect icons.

## Perf budget

Off: a flag check per frame per extra (no allocations, no world access).
