mod arguments;
mod bench;
mod chrome;
mod editor;
mod palette;
mod unsaved;
mod window;

use arguments::Arguments;
use std::process::ExitCode;

fn main() -> ExitCode {
    match Arguments::read() {
        Ok(arguments) => coffee::run(move |cx| {
            let (editor, window) = window::open(&arguments, cx);
            if let Some(bench) = arguments.bench {
                bench::start(bench, arguments.file, editor, window, cx);
            }
        }),
        Err(error) => {
            eprintln!("coffee-editor: {error}");
            ExitCode::FAILURE
        }
    }
}
