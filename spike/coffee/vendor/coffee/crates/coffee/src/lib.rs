//! Coffee: a Rust UI framework for macOS, iOS and the web. Building an app with it: read .docs/guide.md,
//! .docs/reference.md and .docs/recipes.md in the Coffee repo (AGENTS.md there says which is which).

#[cfg_attr(not(target_arch = "wasm32"), macro_use)]
#[cfg_attr(target_arch = "wasm32", path = "web/sys.rs")]
#[doc(hidden)]
pub mod sys;
#[cfg_attr(target_arch = "wasm32", path = "web/accessibility.rs")]
mod a11y;
#[cfg(not(target_arch = "wasm32"))]
mod activation;
mod anim;
mod app;
mod canvas;
mod credit;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod dev;
#[cfg(not(target_arch = "wasm32"))]
mod driver;
#[cfg_attr(target_arch = "wasm32", path = "web/editing.rs")]
mod editing;
mod event;
mod geom;
#[cfg_attr(target_arch = "wasm32", path = "web/gpu.rs")]
mod gpu;
mod gradient;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod hot;
#[cfg_attr(target_arch = "wasm32", path = "web/image.rs")]
mod image;
mod input;
#[cfg(feature = "preheat")]
mod preload;
/// The predictor behind `on_preload`, for the [`Scene`](preheat::Scene) `cx.preheat_scene` fills.
#[cfg(feature = "preheat")]
pub use preheat;
#[cfg(not(target_arch = "wasm32"))]
mod keybind;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod inspect;
pub mod json;
mod layout;
#[cfg(not(target_arch = "wasm32"))]
mod menu;
mod node;
#[cfg(not(target_arch = "wasm32"))]
mod pacing;
#[cfg(not(target_arch = "wasm32"))]
pub mod pasteboard;
#[cfg(target_os = "macos")]
pub mod http;
#[cfg(target_os = "macos")]
pub mod keychain;
#[cfg(target_os = "macos")]
pub mod crypto;
#[cfg(target_os = "macos")]
pub mod websocket;
mod paint;
mod path;
#[cfg(not(target_arch = "wasm32"))]
mod perf;
mod platform;

/// Host Coffee in a UIKit view you own, including in an app extension.
#[cfg(target_os = "ios")]
pub mod ios {
    pub use crate::platform::{detach, embed};
}
#[cfg(not(target_arch = "wasm32"))]
mod popover;
#[cfg(not(target_arch = "wasm32"))]
mod status_item;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod probe;
#[cfg(not(target_arch = "wasm32"))]
mod queue;
mod raster;
#[cfg(not(target_arch = "wasm32"))]
mod record;
mod scene;
mod scroll;
mod scrollbar;
mod scrolling;
mod style;
#[cfg_attr(target_arch = "wasm32", path = "web/task.rs")]
mod task;
#[cfg_attr(target_arch = "wasm32", path = "web/text.rs")]
mod text;
#[cfg(not(target_arch = "wasm32"))]
mod textinput;
#[cfg(not(target_arch = "wasm32"))]
mod toolbar;

pub use app::{run, Cx, Entity, Material, Quit, View, Window, WindowId};
pub use event::{Event, Mods, Paths, Phase};
pub use canvas::Canvas;
pub use path::{Cap, Join, Path, Stroke};
pub use image::{image_size, Pixels};
pub use geom::{pt, size, Insets, Point, Rect, Size};
pub use gradient::Gradient;
pub use node::{
    button, canvas, col, editor, image, input, keep, list, masonry, row, spacer, stack, symbol, text, view, AnyView,
    IntoChild, IntoImage, LineStyle, Node, Points, Role, TextEdit,
};
pub use style::{rgb, rgba, round_lengths, Anchor, Color, Cursor, Curve, Font, Haptic, Shadow, Spring};
pub use scrolling::Scroll;
pub use task::{channel, on_main, post, Receiver, Sender, Timer};
#[cfg(target_os = "macos")]
pub use {gpu::{frame_in_flight, last_frame_done}, platform::textclient::TextClient};
pub use text::{full_line_layout, quarter_pixel_pens, text_advance, text_size, text_width};

#[cfg(not(target_arch = "wasm32"))]
pub use {
    app::LoginItem,
    driver::{run_test, Drive, Driver, Shot, WideShot},
    gpu::{saturating_alpha, unmanaged_color},
    menu::{Mark, Menu},
    node::native,
    platform::{accessory, AlertStyle},
    popover::{Edge, Popover, PopoverBehavior, PopoverId},
    status_item::{StatusItem, StatusItemHandle, StatusItemId},
    sys::run_loop_soon,
    task::{Alert, OpenPanel, SavePanel},
    toolbar::Toolbar,
};
