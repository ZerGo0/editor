use super::events;
use super::script::{Next, POLL, Session, Step, once, open, pause};
use coffee::sys::clock::footprint;
use coffee::sys::media_time;
use coffee::{frame_in_flight, last_frame_done};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::{fs, mem};

const SAMPLES: usize = 100;
const CARETS: usize = 100;
const TYPED: [char; 6] = ['a', 's', 'd', 'f', 'g', 'h'];
const SCROLL_PIXELS: i32 = -37;
const GAP: f64 = 0.040;
const GAP_JITTER: f64 = 0.001;
const JITTER_STEPS: usize = 17;
const JITTER_STRIDE: usize = 7;
const TIMEOUT: f64 = 1.0;
const SETTLE: f64 = 3.0;

#[derive(Clone, Copy)]
enum Input {
    Key,
    Scroll,
}

type Samples = Rc<RefCell<Vec<f64>>>;

pub fn steps(file: PathBuf) -> Vec<Step> {
    let opened = Rc::new(Cell::new(0.0));
    let missed = Rc::new(Cell::new(0));
    let series: [Samples; 3] = Default::default();
    let [one, many, scroll] = &series;
    let sample = |input, samples: &Samples| sampler(input, samples.clone(), missed.clone());
    let report = {
        let (opened, missed, series) = (opened.clone(), missed.clone(), series.clone());
        once(move |s| write(s, opened.get(), missed.get(), &series))
    };
    vec![
        pause(SETTLE),
        open(file, opened),
        pause(SETTLE),
        carets(1),
        sample(Input::Key, one),
        carets(CARETS),
        sample(Input::Key, many),
        carets(1),
        sample(Input::Scroll, scroll),
        report,
    ]
}

fn carets(count: usize) -> Step {
    once(move |s| {
        s.update(move |editor, cx| {
            editor.edit(cx, |doc| {
                let middle = doc.line_count() / 2;
                let ends: Vec<_> = (middle..middle + count).map(|line| doc.line_end(line)).collect();
                doc.place_carets(ends);
            });
        });
    })
}

fn sampler(input: Input, samples: Samples, missed: Rc<Cell<usize>>) -> Step {
    let mut pending: Option<(f64, u64)> = None;
    let mut sent = 0;
    Box::new(move |s| {
        if let Some((start, frames)) = pending {
            let (count, done) = last_frame_done();
            if count > frames {
                samples.borrow_mut().push((done - start) * 1000.0);
            } else if media_time() - start > TIMEOUT {
                missed.set(missed.get() + 1);
            } else {
                return Next::Again(POLL);
            }
            pending = None;
            return Next::Again(GAP + GAP_JITTER * (sent * JITTER_STRIDE % JITTER_STEPS) as f64);
        }
        if sent == SAMPLES {
            return Next::Done;
        }
        if frame_in_flight() {
            return Next::Again(POLL);
        }
        let frames = last_frame_done().0;
        pending = Some((media_time(), frames));
        match input {
            Input::Key => events::key(s.view, TYPED[sent % TYPED.len()], 0),
            Input::Scroll => events::scroll(s.view, SCROLL_PIXELS),
        }
        sent += 1;
        Next::Again(POLL)
    })
}

fn write(s: &Session, opened: f64, missed: usize, series: &[Samples; 3]) {
    let [one, many, scroll] = series.each_ref().map(|v| format!("{:?}", mem::take(&mut *v.borrow_mut())));
    let (memory, peak) = footprint();
    let json = format!(
        "{{\"open_ms\": {opened}, \"missed\": {missed}, \"memory\": {memory}, \"peak_memory\": {peak}, \
         \"key_1\": {one}, \"key_100\": {many}, \"scroll\": {scroll}}}\n"
    );
    fs::write(&s.out, json).expect("the results can be written");
}
