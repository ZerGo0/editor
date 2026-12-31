mod checks;
mod events;
mod latency;
mod script;
mod shots;

use crate::editor::EditorView;
use coffee::{Cx, Entity, WindowId};
use script::Session;
use std::path::PathBuf;

pub struct Bench {
    pub name: String,
    pub out: PathBuf,
}

pub fn start(bench: Bench, file: Option<PathBuf>, editor: Entity<EditorView>, window: WindowId, cx: &mut Cx) {
    let session = Session::new(editor, window, bench.out, cx);
    let file = file.expect("a benchmark needs a file argument");
    let steps = match bench.name.as_str() {
        "latency" => latency::steps(file),
        "checks" => checks::steps(file),
        "shots" => shots::steps(file),
        "large-shot" => shots::large(file),
        name => panic!("unknown benchmark {name}"),
    };
    script::run(session, steps);
}
