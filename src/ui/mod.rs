//! The egui user interface.
mod app;
mod bidi;
mod dialogs;
mod icons;
mod integration_page;
pub mod layout;
mod pages;
mod pathtip;
mod preview;
mod quick;
mod results;
mod theme;
mod thumbcache;
mod toolbar;
mod views;
mod widgets;

pub use app::{run, Options};
