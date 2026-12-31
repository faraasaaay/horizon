//! Horizon's extras in the game (`docs/extras.md`); a native mod's zoom (`native_zoom`) on the
//! camera; clicks and frame times for mods (`native_clicks`, `native_frame_rate`).
//! Each hook does nothing while its extra is off and no mod uses it.
#[path = "extras/reconnect.rs"]
mod reconnect;

use super::{Game, Screen, play_input::mouse_hold_index};
use horizon_client::{
    extras::{Cps, FpsCounter, fov_target},
    extras_hud::Corners,
    hud::HudBatch,
};
use std::{collections::HashSet, time::Duration};
use winit::event::MouseButton;

#[derive(Default)]
pub(super) struct ExtrasState {
    fps: FpsCounter,
    /// Raw left and right button state.
    mouse: [bool; 2],
    /// Accepted attack and use presses.
    cps: [Cps; 2],
    /// Captured before pre listeners; shared by the draw and post listeners.
    pub(super) frame_partial_ticks: Option<(f32, f32)>,
}

pub(super) fn release_raw_mouse_buttons(
    mouse: &mut [bool; 2],
    physical: &HashSet<MouseButton>,
    held_elsewhere: [bool; 2],
) {
    for (slot, button) in [MouseButton::Left, MouseButton::Right]
        .into_iter()
        .enumerate()
    {
        mouse[slot] &= held_elsewhere[slot] || physical.contains(&button);
    }
}

impl Game<'_> {
    pub(super) fn reconcile_export_mouse_buttons(&mut self, held_elsewhere: [bool; 2]) {
        release_raw_mouse_buttons(
            &mut self.extras.mouse,
            &self.physical_buttons,
            held_elsewhere,
        );
    }

    fn extras_now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }
    pub(super) fn extras_mouse(&mut self, button: MouseButton, pressed: bool) {
        if let Some(i) = mouse_hold_index(button) {
            self.extras.mouse[i] = pressed;
        }
    }
    /// Count the same presses as the HUD, after mixed input has merged overlapping holds.
    pub(super) fn extras_click(&mut self, button: MouseButton) {
        if let Some(i) = mouse_hold_index(button) {
            let now = self.extras_now();
            self.extras.cps[i].click(now);
        }
    }
    /// Once per frame: the frame's time, and keys let go behind screens.
    pub(super) fn extras_frame(&mut self, elapsed: Duration) {
        // Under agent control the window may lack focus without pausing.
        let focused = self.focused || self.control.is_some();
        let playing = self.screen == Screen::Playing && self.title.is_none() && focused;
        if !playing {
            self.extras.mouse = [false; 2];
        }
        self.sync_reconnect_setting();
        // For mods (`render.frame-stats`, `native_frame_rate`).
        let now = self.extras_now();
        self.extras.fps.record(now, elapsed.as_secs_f32() * 1000.0);
        let (world_partial_tick, partial_tick) = self.frame_partial_ticks();
        self.extras.frame_partial_ticks = Some((world_partial_tick, partial_tick));
        self.native_render_frame_pre(elapsed, world_partial_tick, partial_tick);
        // A clear a mod asked for (in this frame's `RenderFrameEvent.Pre`, or after the last
        // frame was drawn) lands before this frame's particles are drawn, paused or not.
        self.apply_mod_particle_clear();
        self.pvp_frame();
        self.recipes_received_now();
    }
    /// The frame counter for mods: fps, min, 1% low.
    pub(super) fn frame_reading(&self) -> (u32, u32, u32) {
        let r = self.extras.fps.reading();
        (r.fps, r.min, r.low)
    }
    /// Attack and use clicks in the last second.
    pub(super) fn click_reading(&mut self) -> (u32, u32) {
        let now = self.extras_now();
        let [l, r] = &mut self.extras.cps;
        (l.per_second(now) as u32, r.per_second(now) as u32)
    }
    /// Whether the attack and use buttons are held.
    pub(super) fn mouse_held(&self) -> [bool; 2] {
        self.extras.mouse
    }
    /// A mod's zoom in effect (`native_zoom`): (factor, smooth, turning
    /// scale); none is 1.
    fn zoom_now(&self) -> (f32, bool, f64) {
        self.native_zoom_now().map_or((1.0, true, 1.0), |z| {
            (z.factor, z.smooth, f64::from(z.turn))
        })
    }
    /// The field-of-view modifier target, divided by a smooth zoom.
    pub(super) fn zoomed_fov_target(&self, vanilla: f32) -> f32 {
        match self.zoom_now() {
            (factor, true, _) => fov_target(vanilla, factor),
            _ => vanilla,
        }
    }
    /// The field of view in degrees, divided by an instant zoom.
    pub(super) fn zoomed_fov_degrees(&self, fov: f32) -> f32 {
        match self.zoom_now() {
            (factor, false, _) => fov / factor,
            _ => fov,
        }
    }
    /// Mouse turning while zoomed.
    pub(super) fn zoom_turn_scale(&self) -> f64 {
        self.zoom_now().2
    }
    /// Mods' corner panels, in the HUD layer (hidden with F1 by the caller).
    pub(super) fn draw_extras(&mut self, batch: &mut HudBatch) {
        let mut corners = Corners::new(batch.width, batch.height, self.effect_rows_height());
        self.draw_pvp_hud(batch, &mut corners);
        self.native_render_gui_post(batch, &mut corners);
    }
    /// The height the status effect icons take at the top right
    /// (`Hud.extractEffects`: beneficial at y 1, harmful at y 26).
    fn effect_rows_height(&self) -> f32 {
        let effects = &self.potions.effects.list;
        if effects.is_empty() || self.screen != Screen::Playing || self.pvp_effects_shown() {
            return 0.0;
        }
        let harmful = effects.iter().any(|e| {
            horizon_client::brewing::effect(e.id)
                .is_some_and(|d| d.category != horizon_client::brewing::Category::Beneficial)
        });
        if harmful { 50.0 } else { 25.0 }
    }
}
