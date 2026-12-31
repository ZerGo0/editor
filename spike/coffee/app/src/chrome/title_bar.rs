use super::{BAR_HEIGHT, ICON_SIZE, TEXT_SIZE};
use crate::palette::Palette;
use coffee::{Node, row, spacer, symbol, text};

const COMMAND_CENTER_WIDTH: f32 = 420.0;
const COMMAND_CENTER_HEIGHT: f32 = 22.0;

pub fn title_bar(folder: &str, palette: &Palette) -> Node {
    let command_center = row()
        .w(COMMAND_CENTER_WIDTH)
        .h(COMMAND_CENTER_HEIGHT)
        .shrink(1.0)
        .gap(6)
        .items_center()
        .justify_center()
        .rounded(6)
        .border(1, palette.command_border)
        .bg(palette.command)
        .child(symbol("magnifyingglass").size(ICON_SIZE - 2.0).color(palette.muted))
        .child(text(folder).size(TEXT_SIZE).color(palette.muted).truncate());
    row()
        .w_full()
        .h(BAR_HEIGHT)
        .shrink(0.0)
        .items_center()
        .bg(palette.chrome)
        .border_b(1, palette.border)
        .titlebar_drag()
        .child(spacer())
        .child(command_center)
        .child(spacer())
}
