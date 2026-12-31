use super::*;

impl Game<'_> {
    /// `Hud.nextContextualInfoState` as a mod reads it: `Empty` outside a
    /// client world.
    pub(in crate::game) fn current_contextual_bar(&self) -> mod_api::ContextualBar {
        use horizon_client::locator_bar::ContextualBar as Bar;
        if !self.native_window() || self.player.is_none() {
            return mod_api::ContextualBar::Empty;
        }
        let spectator = self.spectator();
        match Bar::next(
            self.waypoints.has_waypoints(),
            !spectator && self.jumpable_mount(),
            self.mount_jumping(),
            !self.creative && !spectator,
            self.experience_recent(),
        ) {
            Bar::Empty => mod_api::ContextualBar::Empty,
            Bar::Experience => mod_api::ContextualBar::Experience,
            Bar::Locator => mod_api::ContextualBar::Locator,
            Bar::JumpableVehicle => mod_api::ContextualBar::JumpableVehicle,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_protocol::packets::play::{
        TrackedWaypoint, WaypointId, WaypointTarget, waypoint_operation,
    };
    use mod_api::ContextualBar as Bar;

    fn track_waypoint(game: &mut Game<'_>, tracked: bool) {
        game.waypoints.apply(&TrackedWaypoint {
            operation: if tracked {
                waypoint_operation::TRACK
            } else {
                waypoint_operation::UNTRACK
            },
            id: WaypointId::Uuid(0x8315),
            style: mod_api::Identifier::parse("minecraft:default").unwrap(),
            color: None,
            target: WaypointTarget::Block([40, 64, 40]),
        });
    }

    /// The read is the HUD's own choice: the locator bar while a waypoint is
    /// tracked, the experience bar otherwise.
    #[test]
    #[ignore = "daily"]
    fn the_contextual_bar_read_follows_the_hud() {
        crate::game::native_entity_refs::tests::with_game(|game| {
            game.options.execution_role = ExecutionRole::Client;
            game.creative = false;
            assert_eq!(
                game.current_contextual_bar(),
                Bar::Empty,
                "outside a client world the read is Empty"
            );
            game.player = Some(
                horizon_client::motion::PlayerMotion::new(
                    game.motion,
                    horizon_core::geometry::Vec3::new(0.5, 64.0, 0.5),
                )
                .unwrap(),
            );
            assert_eq!(game.current_contextual_bar(), Bar::Experience);
            track_waypoint(game, true);
            assert_eq!(game.current_contextual_bar(), Bar::Locator);
            track_waypoint(game, false);
            assert_eq!(game.current_contextual_bar(), Bar::Experience);
        });
    }
}
