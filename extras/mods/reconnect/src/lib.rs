//! Built-in auto-reconnect mod. The host registers its lifecycle hook before startup.
#![forbid(unsafe_code)]

use mod_api::{ModEntry, Side};

/// Embedded built-in manifest.
pub const MANIFEST_TOML: &str = include_str!("../horizon-mod.toml");
/// Built-in identity.
pub const BUILT: mod_api::__private::native::BuiltMod = mod_api::__private::native::BuiltMod {
    id: "horizon_reconnect",
    version: env!("CARGO_PKG_VERSION"),
    side: Side::Client,
};

/// Construct the entry controlled by the Mods screen.
pub fn entry() -> ModEntry {
    ModEntry::new(BUILT.id, Box::new(ReconnectMod))
}

#[derive(Default)]
struct ReconnectMod;
#[mod_api::horizon_mod]
impl mod_api::Hooks for ReconnectMod {}

use horizon_platform::hooks::{Ended, Hooks, Server, seat};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A planned attempt.
pub use horizon_platform::hooks::Reconnect as Retry;

/// Seconds before each attempt; there are no more after the last.
pub const DELAYS: [u64; 5] = [5, 10, 20, 40, 60];
/// Staying connected this long counts the next drop as a fresh one.
pub const STABLE: Duration = Duration::from_secs(60);

/// Only try again after a temporary failure. In particular a localized
/// kick or ban takes precedence over any restart text in its message.
pub fn allowed(reason: &str, key: Option<&str>, from_server: bool) -> bool {
    use horizon_platform::hooks::disconnect::{DisconnectKind, classify};
    matches!(
        classify(reason, key, from_server),
        DisconnectKind::NetworkError | DisconnectKind::ServerClosed
    )
}

/// Attempts at one address.
#[derive(Debug, Default)]
pub struct Tracker {
    address: Option<String>,
    /// The player name the connection used.
    name: String,
    lan: bool,
    /// Attempts already made since the last stable connection.
    attempts: usize,
    joined: Option<Instant>,
}
impl Tracker {
    /// A connection to `address` as `name` starts: a new address starts
    /// counting anew.
    pub fn connecting(&mut self, address: &str, name: &str, lan: bool) {
        if self.address.as_deref() != Some(address) {
            self.address = Some(address.to_owned());
            self.attempts = 0;
        }
        self.name = name.to_owned();
        self.lan = lan;
        self.joined = None;
    }
    /// The server let the player in.
    pub fn joined(&mut self, now: Instant) {
        self.joined = Some(now);
    }
    /// The player left on purpose, or cancelled: nothing to retry.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    /// The connection ended: the next attempt, or None (not allowed, or
    /// out of attempts).
    pub fn ended(
        &mut self,
        reason: &str,
        key: Option<&str>,
        from_server: bool,
        now: Instant,
    ) -> Option<Retry> {
        if self
            .joined
            .take()
            .is_some_and(|t| now.saturating_duration_since(t) >= STABLE)
        {
            self.attempts = 0;
        }
        let address = self.address.clone()?;
        if !allowed(reason, key, from_server) || self.attempts >= DELAYS.len() {
            self.reset();
            return None;
        }
        let delay = Duration::from_secs(DELAYS[self.attempts]);
        self.attempts += 1;
        Some(Retry {
            address,
            name: self.name.clone(),
            lan: self.lan,
            at: now + delay,
            attempt: self.attempts,
            attempts: DELAYS.len(),
        })
    }
}

/// The player in each splitscreen seat has an independent setting and retry budget.
pub static HOOKS: AutoReconnect = AutoReconnect {
    seats: Mutex::new(Vec::new()),
};

pub struct AutoReconnect {
    seats: Mutex<Vec<Seat>>,
}

#[derive(Default)]
struct Seat {
    tracker: Tracker,
    enabled: bool,
}

impl AutoReconnect {
    /// The `autoReconnect` setting of the player whose turn it is.
    pub fn set_enabled(&self, on: bool) {
        self.with(|s| {
            s.enabled = on;
            if !on {
                s.tracker.reset();
            }
        });
    }
    fn with<T>(&self, f: impl FnOnce(&mut Seat) -> T) -> T {
        let mut seats = self.seats.lock().unwrap_or_else(|e| e.into_inner());
        let i = seat();
        if seats.len() <= i {
            seats.resize_with(i + 1, Seat::default);
        }
        f(&mut seats[i])
    }
}

// This page and lifecycle adapter are registered before the host selects mods.
// An absent entry (for example on a dedicated server) has no behavior.
fn active() -> bool {
    mod_api::__private::mod_index(BUILT.id).is_some_and(mod_api::__private::mod_index_on)
}

impl Hooks for AutoReconnect {
    fn connecting(&self, server: &Server<'_>) {
        self.with(|s| {
            s.tracker
                .connecting(server.address, server.name, server.lan)
        });
    }
    fn joined(&self) {
        self.with(|s| s.tracker.joined(Instant::now()));
    }
    fn left(&self) {
        self.with(|s| s.tracker.reset());
    }
    fn ended(&self, end: &Ended<'_>) -> Option<Retry> {
        self.with(|s| {
            if !s.enabled || !active() {
                s.tracker.reset();
                return None;
            }
            s.tracker
                .ended(end.reason, end.key, end.from_server, Instant::now())
        })
    }
}

use horizon_platform::pages::{Act, Label, Page, Place, Row};
use horizon_platform::settings::Store;

const KEY: &str = "autoReconnect";
impl Store for AutoReconnect {
    fn file(&self) -> &'static str {
        "horizon-extras.txt"
    }
    fn owns(&self, key: &str) -> bool {
        key == KEY
    }
    fn defaults(&self) {
        self.set_enabled(false);
    }
    fn load(&self, _: &str, value: &str) {
        if let Ok(on) = value.parse() {
            self.set_enabled(on);
        }
    }
    fn save(&self, line: &mut dyn FnMut(&str, &str)) {
        line(KEY, if self.is_default() { "false" } else { "true" });
    }
    fn is_default(&self) -> bool {
        self.with(|s| !s.enabled)
    }
}

impl Page for AutoReconnect {
    fn id(&self) -> &'static str {
        "horizon-reconnect.extras"
    }
    fn title(&self) -> &'static str {
        "horizon.extras.header.multiplayer"
    }
    fn place(&self) -> Place {
        Place::Extras
    }
    fn rows(&self, rows: &mut Vec<Row>) {
        if active() {
            rows.push(Row::Toggle {
                label: "horizon.extras.auto_reconnect",
                on: !self.is_default(),
            });
        }
    }
    fn act(&self, row: usize, act: Act) {
        if active() && row == 0 && matches!(act, Act::Press | Act::PressBack) {
            self.set_enabled(self.is_default());
        }
    }
    fn tooltip(&self, _: usize) -> Option<Label> {
        Some(Label::Key("horizon.extras.auto_reconnect.tooltip"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_preference_and_page_drive_the_live_connection() {
        mod_api::testing::with_mods(vec![entry()].into(), || {
            let hooks = AutoReconnect {
                seats: Mutex::new(Vec::new()),
            };
            let server = Server::new("example.org", "A", false);
            let lost = Ended::new("Timed out", Some("disconnect.timeout"), false);
            hooks.connecting(&server);
            assert!(hooks.ended(&lost).is_none());
            assert!(hooks.owns("autoReconnect"));
            hooks.load("autoReconnect", "true");
            hooks.connecting(&server);
            assert_eq!(hooks.ended(&lost).unwrap().attempt, 1);
            let mut rows = vec![];
            hooks.rows(&mut rows);
            assert!(matches!(&rows[..], [Row::Toggle { on: true, .. }]));
            hooks.act(0, Act::Press);
            hooks.connecting(&server);
            assert!(hooks.ended(&lost).is_none());
            let mut saved = String::new();
            hooks.save(&mut |k, v| saved = format!("{k}:{v}"));
            assert_eq!(saved, "autoReconnect:false");
        });
    }

    #[test]
    fn no_retries_or_controls_without_the_client_mod() {
        let hooks = AutoReconnect {
            seats: Mutex::new(Vec::new()),
        };
        mod_api::testing::with_mods(vec![].into(), || {
            hooks.set_enabled(true);
            hooks.connecting(&Server::new("example.org", "A", false));
            assert!(
                hooks
                    .ended(&Ended::new("Timed out", Some("disconnect.timeout"), false))
                    .is_none()
            );
            let mut rows = vec![];
            hooks.rows(&mut rows);
            assert!(rows.is_empty());
            assert!(!hooks.is_default(), "the saved preference survives");
        });
    }

    #[test]
    fn reconnect_keeps_the_selected_server_kind() {
        let mut tracker = Tracker::default();
        let now = Instant::now();
        tracker.connecting("127.0.0.1:25565", "Tester", true);
        assert!(tracker.ended("Server closed", None, true, now).unwrap().lan);
        tracker.connecting("127.0.0.1:25565", "Tester", false);
        assert!(!tracker.ended("Server closed", None, true, now).unwrap().lan);
    }

    #[test]
    fn only_lost_connections_and_shutdowns_are_retried() {
        assert!(allowed(
            "Connection reset by peer (os error 104)",
            None,
            false
        ));
        assert!(allowed("Connection refused (os error 111)", None, false));
        assert!(allowed("Server closed", None, true));
        assert!(allowed("Timed out", None, true));
        assert!(allowed("The server is full!", None, true));
        assert!(allowed("Server is restarting, back soon", None, true));
        assert!(!allowed("Kicked by an operator", None, true));
        assert!(!allowed(
            "You are banned from this server.\nReason: griefing",
            None,
            true
        ));
        assert!(!allowed(
            "You are not white-listed on this server!",
            None,
            true
        ));
        assert!(!allowed("You logged in from another location", None, true));
        assert!(!allowed("Incompatible client! Please use 26.3", None, true));
        assert!(!allowed("You have been idle for too long!", None, true));
        assert!(
            !allowed("Go away", None, true),
            "unknown server reasons are not retried"
        );
        assert!(!allowed(
            "This server is in online mode. Horizon only joins offline-mode servers.",
            Some("horizon.multiplayer.not_signed_in"),
            true
        ));
        assert!(!allowed("Kicked for spamming", None, false));
        // A peer-state cap refusal (cookies, registries) will hit again on
        // the next attempt: never retried, whatever published it.
        assert!(!allowed(
            "The server sent more state than the game can hold (server stored more than 256 distinct cookies)",
            Some("horizon.multiplayer.peer_state_too_large"),
            false
        ));
    }

    #[test]
    fn online_mode_login_failures() {
        // The client's join with the session service (net.rs: Err, with
        // vanilla's disconnect.loginFailedInfo texts and the inner key).
        let failed = |why: &str| format!("Failed to log in: {why}");
        assert!(!allowed(
            &failed("Invalid session (try restarting your game and the launcher)"),
            Some("disconnect.loginFailedInfo.invalidSession"),
            false
        ));
        assert!(!allowed(
            &failed("You are banned from playing online"),
            Some("disconnect.loginFailedInfo.userBanned"),
            false
        ));
        assert!(!allowed(
            &failed("Multiplayer is disabled. Please check your Microsoft account settings."),
            Some("disconnect.loginFailedInfo.insufficientPrivileges"),
            false
        ));
        assert!(!allowed(
            "You are not signed in",
            Some("horizon.multiplayer.not_signed_in"),
            false
        ));
        // Unreachable session servers are worth another try.
        assert!(allowed(
            &failed("The authentication servers are currently not reachable. Please try again."),
            Some("disconnect.loginFailedInfo.serversUnavailable"),
            false
        ));
        assert!(allowed(&failed("Connection timed out"), None, false));
        // The server's side: its username check failed, or its session
        // servers are down.
        assert!(!allowed("Failed to verify username!", None, true));
        assert!(allowed(
            "Authentication servers are down. Please try again later. Sorry!",
            Some("multiplayer.disconnect.authservers_down"),
            true
        ));
    }

    #[test]
    fn attempts_back_off_and_stop() {
        let mut t = Tracker::default();
        let now = Instant::now();
        t.connecting("localhost:25565", "Tester", false);
        let mut delays = Vec::new();
        while let Some(r) = t.ended("Connection refused", None, false, now) {
            assert_eq!(
                (r.address.as_str(), r.name.as_str()),
                ("localhost:25565", "Tester")
            );
            assert_eq!(r.attempt, delays.len() + 1);
            delays.push(r.at.duration_since(now).as_secs());
            t.connecting(&r.address, &r.name, false);
        }
        assert_eq!(delays, DELAYS);
        // Out of attempts, the tracker forgets the address.
        assert_eq!(t.ended("Connection refused", None, false, now), None);
    }

    #[test]
    fn a_short_stay_does_not_reset_the_count() {
        let mut t = Tracker::default();
        let now = Instant::now();
        t.connecting("a", "P", false);
        for _ in 0..DELAYS.len() {
            t.connecting("a", "P", false);
            t.joined(now);
            assert!(
                t.ended("Server closed", None, true, now + Duration::from_secs(5))
                    .is_some()
            );
        }
        t.connecting("a", "P", false);
        t.joined(now);
        assert_eq!(
            t.ended("Server closed", None, true, now + Duration::from_secs(5)),
            None
        );
        // A minute connected starts over.
        t.connecting("a", "P", false);
        for _ in 0..3 {
            t.ended("Timed out", None, true, now);
            t.connecting("a", "P", false);
        }
        t.joined(now);
        let r = t.ended("Timed out", None, true, now + STABLE).unwrap();
        assert_eq!(r.attempt, 1);
    }

    #[test]
    fn kicks_and_leaving_reset_and_new_addresses_start_over() {
        let mut t = Tracker::default();
        let now = Instant::now();
        t.connecting("a", "P", false);
        assert!(t.ended("Server closed", None, true, now).is_some());
        assert_eq!(t.ended("Kicked by an operator", None, true, now), None);
        assert_eq!(
            t.ended("Server closed", None, true, now),
            None,
            "forgotten after a kick"
        );
        t.connecting("a", "P", false);
        t.ended("Server closed", None, true, now);
        t.connecting("b", "P", false);
        assert_eq!(
            t.ended("Server closed", None, true, now).unwrap().attempt,
            1
        );
        let mut t = Tracker::default();
        assert_eq!(
            t.ended("Server closed", None, true, now),
            None,
            "never connected"
        );
    }

    #[test]
    fn each_splitscreen_seat_keeps_its_own_attempts_and_setting() {
        mod_api::testing::with_mods(vec![entry()].into(), || {
            use horizon_hooks::engine::set_seat;
            let hooks = AutoReconnect {
                seats: Mutex::new(Vec::new()),
            };
            let lost = Ended::new("Timed out", Some("disconnect.timeout"), false);
            for (seat, on) in [(0, false), (1, true)] {
                set_seat(seat);
                hooks.set_enabled(on);
                hooks.connecting(&Server::new("example.org", "Player", false));
            }
            // P2 has it on: an attempt in 5 s. P1 has it off: none, and P2's state stays.
            set_seat(1);
            assert_eq!(hooks.ended(&lost).map(|r| r.attempt), Some(1));
            set_seat(0);
            assert_eq!(hooks.ended(&lost), None);
            set_seat(1);
            hooks.connecting(&Server::new("example.org", "Player", false));
            assert_eq!(hooks.ended(&lost).map(|r| r.attempt), Some(2));
            // P2 leaving on purpose starts it over.
            hooks.left();
            hooks.connecting(&Server::new("example.org", "Player", false));
            assert_eq!(hooks.ended(&lost).map(|r| r.attempt), Some(1));
            set_seat(0);
        });
    }

    #[test]
    fn the_countdown_rounds_up() {
        let now = Instant::now();
        let r = Retry {
            address: "a".into(),
            name: "P".into(),
            lan: false,
            at: now + Duration::from_millis(4200),
            attempt: 2,
            attempts: DELAYS.len(),
        };
        assert_eq!(r.seconds_left(now), 5);
        assert!(!r.due(now));
        assert!(r.due(now + Duration::from_secs(5)));
        assert_eq!(r.seconds_left(now + Duration::from_secs(9)), 0);
    }
}
