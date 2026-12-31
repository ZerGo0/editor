mod sidebar;
mod status_bar;
mod tab_bar;
mod title_bar;

pub use sidebar::Sidebar;
pub use status_bar::StatusBar;
pub use tab_bar::TabBar;
pub use title_bar::title_bar;

pub const TEXT_SIZE: f32 = 13.0;
pub const SMALL_TEXT_SIZE: f32 = 12.0;
pub const ICON_SIZE: f32 = 14.0;
pub const ROW_HEIGHT: f32 = 22.0;
pub const BAR_HEIGHT: f32 = 35.0;
