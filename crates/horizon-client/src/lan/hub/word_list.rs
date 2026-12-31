//! The server and all resident regions share an immutable matcher for `text_allowed`.
//! Chat moderation is handled by server mods.
use super::Hub;
use horizon_server_files::chat_guard::{self, ChatGuard};

pub type SharedChatGuard = chat_guard::WordList;

impl Hub {
    /// Compatibility entry for a host supplying the older guard interface.
    pub fn set_chat_filter(&mut self, guard: Option<Box<dyn ChatGuard>>) {
        self.chat_filter = guard.map(chat_guard::word_list);
    }

    pub fn chat_filter_matches(&self, text: &str) -> bool {
        self.chat_filter
            .as_ref()
            .is_some_and(|matches| matches(text))
    }
}
