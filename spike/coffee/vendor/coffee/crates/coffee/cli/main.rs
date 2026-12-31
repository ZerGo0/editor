//! `coffee`: create, run, and ship Coffee apps, and inspect and drive running ones.

#[cfg(target_os = "macos")]
mod bundle;
#[cfg(target_os = "macos")]
mod commands;
#[cfg(target_os = "macos")]
mod defs;
#[cfg(target_os = "macos")]
mod deps;
#[cfg(target_os = "macos")]
mod dev;
#[cfg(target_os = "macos")]
mod fw;
#[cfg(target_os = "macos")]
mod ios;
#[cfg(target_os = "macos")]
mod new;
#[cfg(target_os = "macos")]
mod project;
#[cfg(target_os = "macos")]
mod release;
#[cfg(target_os = "macos")]
mod sys;
#[cfg(target_os = "macos")]
mod toml;
#[cfg(target_os = "macos")]
mod xcode;

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    commands::main()
}

#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    eprintln!("coffee builds apps on a Mac. For the browser, see https://github.com/Cafekery/Coffee/blob/main/.docs/web.md");
    std::process::ExitCode::FAILURE
}
