//! Shared classification of multiplayer disconnects, including localized messages.

pub const BUILD_MISMATCH: &str = "horizon.multiplayer.build_mismatch";

/// Why the last connection ended, coarse enough for a mod to decide whether a
/// reconnect is sensible. The reason text carries the detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The server removed the player: a kick, a ban, or a whitelist refusal.
    Kicked,
    /// The server closed, is restarting, or the attempt timed out: retryable.
    ServerClosed,
    /// The connection itself failed.
    NetworkError,
    /// Anything else.
    Other,
}

/// Kicks, bans, whitelists, version refusals and the account's session
/// refusals (`disconnect.loginFailedInfo.*` but the unreachable session
/// servers, the server's failed username check, joining an online-mode
/// server without an account): never.
const NEVER_WORDS: [&str; 13] = [
    "ban",
    "kick",
    "white-list",
    "whitelist",
    "incompatible",
    "outdated",
    "another location",
    "online mode",
    "invalid server address",
    "invalid session",
    "multiplayer is disabled",
    "failed to verify username",
    "microsoft account",
];

/// The server going away for a while: vanilla's shutdown and time-out
/// reasons, a full server, a slow login, the server's own session
/// servers being down, and restart messages.
const RETRY_WORDS: [&str; 6] = [
    "server closed",
    "timed out",
    "the server is full",
    "took too long to log in",
    "authentication servers",
    "restart",
];

/// The keyword lists as the keys those texts carry: bans, kicks,
/// whitelists, version refusals, the account's session refusals and
/// Horizon's own refusals: never. Shutdowns, timeouts, a full server, a
/// slow login and the session servers being down: retry.
const NEVER_KEYS: [&str; 17] = [
    "multiplayer.disconnect.banned",
    "multiplayer.disconnect.ip_banned",
    "multiplayer.disconnect.kicked",
    "multiplayer.disconnect.not_whitelisted",
    "multiplayer.disconnect.incompatible",
    "multiplayer.disconnect.outdated_client",
    "multiplayer.disconnect.outdated_server",
    "multiplayer.disconnect.duplicate_login",
    "multiplayer.disconnect.unverified_username",
    "disconnect.loginFailedInfo.invalidSession",
    "disconnect.loginFailedInfo.insufficientPrivileges",
    "disconnect.loginFailedInfo.userBanned",
    "horizon.multiplayer.not_signed_in",
    "horizon.multiplayer.invalid_address",
    "horizon.multiplayer.incoming_too_large",
    "horizon.multiplayer.peer_state_too_large",
    BUILD_MISMATCH,
];
const RETRY_KEYS: [&str; 6] = [
    "multiplayer.disconnect.server_shutdown",
    "multiplayer.disconnect.server_full",
    "multiplayer.disconnect.slow_login",
    "multiplayer.disconnect.authservers_down",
    "disconnect.loginFailedInfo.serversUnavailable",
    "disconnect.timeout",
];

/// Classify a disconnect from its reason, translation key, and origin. Keys
/// decide when known; unknown keys fall back to the message.
pub fn classify(reason: &str, key: Option<&str>, from_server: bool) -> Cause {
    if key.is_some_and(|k| {
        k == "disconnect.loginFailedInfo" || NEVER_KEYS.iter().any(|base| k.starts_with(base))
    }) {
        return Cause::Kicked;
    }
    if key.is_some_and(|k| RETRY_KEYS.iter().any(|base| k.starts_with(base))) {
        return Cause::ServerClosed;
    }
    let r = reason.to_lowercase();
    if NEVER_WORDS.iter().any(|w| r.contains(w)) {
        return Cause::Kicked;
    }
    if RETRY_WORDS.iter().any(|w| r.contains(w)) {
        return Cause::ServerClosed;
    }
    if !from_server {
        return Cause::NetworkError;
    }
    Cause::Other
}

/// Internal adapter for the existing Extras setting and legacy menu mixins.
/// The built-in provider supplies the policy. Only it receives direct calls
/// through `horizon_client::reconnect::HOOKS`.
pub trait Provider: crate::Hooks {
    fn available(&self) -> bool;
    fn set_enabled(&self, on: bool);
}

pub struct AutoReconnect(std::sync::OnceLock<Option<&'static dyn Provider>>);
pub static LEGACY: AutoReconnect = AutoReconnect(std::sync::OnceLock::new());

/// The official client supplies the provider before the first settings or connection event.
pub fn register(provider: &'static dyn Provider) -> Result<(), crate::TooLate> {
    LEGACY.0.set(Some(provider)).map_err(|_| crate::TooLate)
}

impl AutoReconnect {
    fn provider(&self) -> Option<&'static dyn Provider> {
        *self.0.get_or_init(|| None)
    }
    pub fn available(&self) -> bool {
        self.provider().is_some_and(Provider::available)
    }
    pub fn set_enabled(&self, on: bool) {
        if let Some(provider) = self.provider() {
            provider.set_enabled(on);
        }
    }
}

impl crate::Hooks for AutoReconnect {
    fn connecting(&self, server: &crate::Server<'_>) {
        if let Some(provider) = self.provider() {
            provider.connecting(server);
        }
    }
    fn joined(&self) {
        if let Some(provider) = self.provider() {
            provider.joined();
        }
    }
    fn left(&self) {
        if let Some(provider) = self.provider() {
            provider.left();
        }
    }
    fn ended(&self, end: &crate::Ended<'_>) -> Option<crate::Reconnect> {
        self.provider()?.ended(end)
    }
}
