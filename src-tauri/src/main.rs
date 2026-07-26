// SPDX-License-Identifier: GPL-2.0-or-later
// Suppress the console window that Windows would otherwise open behind a
// release-mode GUI build.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    barq_app_lib::run();
}
