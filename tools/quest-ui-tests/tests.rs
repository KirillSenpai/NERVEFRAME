// SPDX-License-Identifier: MIT OR Apache-2.0
//! Host-side tests of the actual Quest models. No headset, EGL, driver or network access.
#![cfg(test)]
#![allow(dead_code)]

mod checks;
#[path = "../../src/touch_model.rs"]
mod touch_model;
mod controller_preview;
#[path = "../../src/control_link.rs"]
mod control_link;
#[path = "../../src/deck.rs"]
mod deck;
#[path = "../../src/desktop_meter.rs"]
mod desktop_meter;
#[path = "../../src/desktop_ui.rs"]
mod desktop_ui;
#[path = "../../src/game_menu.rs"]
mod game_menu;
#[path = "../../src/keyboard.rs"]
mod keyboard;
#[path = "../../src/lan.rs"]
mod lan;
#[path = "../../src/workspace_store.rs"]
mod workspace_store;

mod keyboard_render {
    pub const PANEL_ASPECT: f32 = 2.75;
}

fn log_message(_: i32, message: &str) {
    eprintln!("{message}");
}
fn pose_matrix(_: openxr::Posef) -> glam::Mat4 {
    unreachable!("GLES rendering requires a physical headset")
}
