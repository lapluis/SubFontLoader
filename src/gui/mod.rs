mod app;
#[cfg(feature = "collation")]
pub mod collation;
mod commands;
mod config;
mod dialogs;
mod dispatch;
mod layout;
mod state;
mod view_model;
mod worker;

pub use app::{run, show_startup_error};
