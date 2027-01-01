//! The official game: the platform's game (`horizon-game`) with Horizon's own in-game parts
//! plugged in through the platform's hooks (docs/layers.md, "How a Horizon crate plugs in").
//! The release builds ship its executable under the game's name, `horizon-client`
//! (`game-build.yml`); horizon-client keeps its own plain executable.
//!
//! Each Horizon crate that runs in the game gives a `&'static` value implementing
//! `horizon_platform::hooks::Hooks`, and its settings store and pages if it has any, and
//! [`register`] adds them. Nothing here depends on an engine crate.
#![forbid(unsafe_code)]

mod mod_audio;

use horizon_platform::hooks::{self, Hooks};
use horizon_platform::{mod_links, pack_browser, pages, settings};

/// Every Horizon part in the game, in the order its hooks run.
const PARTS: [&dyn Hooks; 7] = [
    // The anonymous "I'm playing" ping.
    &horizon_heartbeat::HOOKS,
    // Play with Friends: `friend:` addresses join through its tunnel.
    &horizon_friends::game::HOOKS,
    // The official server in the player's server list.
    &horizon_official_servers::HOOKS,
    // "Playing Horizon" on the player's Discord profile.
    &horizon_discord::HOOKS,
    // The player's own name over their head in third person (docs/extras.md).
    &horizon_name_tag::HOOKS,
    // /pregen in the player's own worlds (docs/extras.md).
    &horizon_pregen::HOOKS,
    // Open and Share for saved performance captures.
    &horizon_perf_share::HOOKS,
];
/// Their settings, in the player's settings files.
const STORES: [&dyn settings::Store; 4] = [
    &horizon_discord::SETTING,
    &horizon_name_tag::SETTING,
    &horizon_pregen::SETTING,
    &mod_audio::SETTING,
];
/// Their rows and pages in the options screens.
const PAGES: [&dyn pages::Page; 4] = [
    &horizon_discord::SECTION,
    &horizon_name_tag::SECTION,
    &horizon_pregen::SECTION,
    &mod_audio::SECTION,
];

/// Clients carry these without requiring a second download or a native rebuild.
const CLIENT_MODS: [horizon_game::BuiltinMod; 2] = [
    horizon_game::BuiltinMod {
        built: horizon_inventory::BUILT,
        manifest_toml: horizon_inventory::MANIFEST_TOML,
        entry: horizon_inventory::entry,
        legacy_preferences: horizon_inventory::settings::legacy_preferences,
    },
    horizon_game::BuiltinMod {
        built: horizon_reconnect::BUILT,
        manifest_toml: horizon_reconnect::MANIFEST_TOML,
        // The host skips this entry if a native package already owns the ID.
        // Only attach the policy when our own built-in was selected.
        entry: || {
            if let Err(e) = hooks::disconnect::register(&horizon_reconnect::HOOKS) {
                log::warn!("Reconnect provider could not register: {e}");
            }
            horizon_reconnect::entry()
        },
        legacy_preferences: |_, _, _| {},
    },
];

/// The product chooses the built-in Mods screen entries' outside links.
static MOD_LINKS: [mod_links::Links; 2] = [
    mod_links::Links {
        id: "minecraft",
        license: None,
        homepage: Some(horizon_addresses::MINECRAFT_WEBSITE),
        issues: Some(horizon_addresses::MINECRAFT_ISSUES),
    },
    mod_links::Links {
        id: "horizon",
        license: Some(horizon_addresses::LICENSE),
        homepage: Some(horizon_addresses::WEBSITE),
        issues: Some(horizon_addresses::BUG_REPORT_FORM),
    },
];

/// Registers Horizon's in-game parts with the game. The executable calls it before it runs the
/// game, and so does the launcher's generated executable for native mods.
pub fn register() {
    // Horizon's mark in the windows and the taskbar (branding: the plain game keeps the default
    // icon), and the menus' look, here too for the native-mod executable, which starts the game
    // without `horizon_game::main`.
    horizon_game::set_icon_png(horizon_theme::ICON_PNG);
    horizon_game::set_launcher_download(horizon_addresses::LAUNCHER_DOWNLOAD);
    horizon_game::give_menu_look();
    for builtin in CLIENT_MODS {
        horizon_game::register_builtin_mod(builtin);
    }
    let late = PARTS.into_iter().map(hooks::register);
    let late = late.chain(STORES.into_iter().map(settings::register));
    let late = late.chain(MOD_LINKS.iter().map(mod_links::register));
    let late = late.chain(std::iter::once(pack_browser::register(
        &horizon_pack_browser::PROVIDER,
    )));
    for result in late.chain(PAGES.into_iter().map(pages::register)) {
        if let Err(e) = result {
            // The executable registered after starting the game: a bug, not a player's problem.
            log::warn!("Horizon: an in-game part did not register: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MOD_LINKS;

    #[test]
    fn bug_report_link_targets_the_guided_form() {
        let link = MOD_LINKS
            .iter()
            .find(|entry| entry.id == "horizon")
            .unwrap();
        assert_eq!(
            link.issues,
            Some("https://playhorizon.dev/docs/troubleshooting#report")
        );
    }
}

#[cfg(test)]
mod bundled_mod_tests {
    use super::*;
    use horizon_mod_package::{Manifest, mod_list::ModList, runtime::Runtime};
    use mod_api::__private::game::Fields;

    #[test]
    fn bundled_mod_defaults_and_legacy_reconnect_controls() {
        let mut runtime = Runtime::default();
        let mut entries = Vec::new();
        for builtin in CLIENT_MODS {
            let manifest = Manifest::parse(builtin.manifest_toml).unwrap();
            let entry = (builtin.entry)();
            assert_eq!(entry.fields().id, manifest.id);
            assert_eq!(builtin.built.id, manifest.id);
            assert_eq!(builtin.built.version, manifest.version);
            assert_eq!(manifest.side, mod_api::Side::Client);
            assert!(manifest.builtin);
            runtime.push_builtin(builtin.built, manifest);
            entries.push(entry);
        }
        assert_eq!(runtime.packages().len(), CLIENT_MODS.len());
        let disabled = ModList::default().effective_disabled(&runtime);
        assert_eq!(
            disabled.iter().map(String::as_str).collect::<Vec<_>>(),
            ["horizon_inventory"]
        );
        let chosen = ModList::parse("mod.horizon_inventory:true\nmod.horizon_reconnect:false\n");
        let off = chosen.effective_disabled(&runtime);
        assert!(!off.contains("horizon_inventory"));
        assert!(off.contains("horizon_reconnect"));
        mod_api::testing::with_mods(entries.into(), || {
            use hooks::{Ended, Server, disconnect};
            let legacy = &disconnect::LEGACY;
            let lost = Ended::new("Timed out", Some("disconnect.timeout"), false);
            let server = Server::new("example.org", "Player", false);
            legacy.set_enabled(true);
            legacy.connecting(&server);
            assert_eq!(legacy.ended(&lost).unwrap().attempt, 1);
            // A native menu resets only this tracker before retrying the same address.
            legacy.left();
            legacy.connecting(&server);
            assert_eq!(legacy.ended(&lost).unwrap().attempt, 1);
            assert!(mod_api::__private::set_mod_enabled(
                "horizon_reconnect",
                false
            ));
            assert!(!legacy.available());
            legacy.connecting(&server);
            assert!(legacy.ended(&lost).is_none());
            assert!(mod_api::__private::set_mod_enabled(
                "horizon_reconnect",
                true
            ));
            assert!(legacy.available());
        });
    }
}
