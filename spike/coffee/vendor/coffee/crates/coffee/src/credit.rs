//! The line naming Coffee, its version and its makers that every app built with Coffee carries.
//! LICENSE asks apps to keep it.

/// `coffee build` reads this out of the executable (`coffee_version` in the CLI's bundle.rs) and
/// web/coffee.js out of the Wasm, so its wording changes in all three.
const LINE: &str = concat!("Made with Coffee ", env!("CARGO_PKG_VERSION"), " by Noah and Jace (https://instant.coffee)");

/// In a section of its own, which `strip` and dead-code removal leave in.
#[used]
#[cfg_attr(any(target_os = "macos", target_os = "ios"), unsafe(link_section = "__TEXT,__coffee"))]
#[cfg_attr(target_arch = "wasm32", unsafe(link_section = "coffee"))]
static SECTION: [u8; LINE.len()] = match LINE.as_bytes().first_chunk() {
    Some(line) => *line,
    None => unreachable!(),
};
