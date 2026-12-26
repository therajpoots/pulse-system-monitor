//! Every number the tests have measured, run after run. From it come the badges on what the newest run has
//! brought, the age of everything else, and the history of each test.

use std::collections::HashMap;

use super::{esc, now_unix, Kind, Options, Results, Test, SCENES};

/// Runs that are kept of each test on each device.
const KEEP: usize = 200;

/// The number one test has reached in one run.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub when: f64,
    pub test: Test,
    /// The graphics card or the volume; empty where there is only one.
    pub on: String,
    pub value: f64,
    /// Numbers can only be compared when this is the same: "30 s, 16 threads".
    pub how: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Age {
    /// From the newest run.
    New,
    /// From a run before that, at this time.
    Old(f64),
}

#[derive(Clone, Debug, Default)]
pub struct Marks {
    /// Oldest first.
    all: Vec<Mark>,
    /// When each test ran last.
    latest: HashMap<(Test, String), f64>,
    /// What the newest run since the start of Pulse has measured.
    fresh: Vec<(Test, String)>,
    /// Sections with something new that nobody has looked at yet.
    unseen: Vec<Kind>,
    /// How many sections the newest run went through.
    sections: usize,
}

impl Marks {
    // ---- questions ----

    pub fn age(&self, test: Test, on: &str) -> Option<Age> {
        if self.is_new(test, on) {
            return Some(Age::New);
        }
        self.latest.get(&(test, on.to_owned())).map(|when| Age::Old(*when))
    }

    /// New numbers are only marked where they stand between older ones. After a run of the whole section
    /// everything is new, and a badge on every line would show nobody where to look.
    fn is_new(&self, test: Test, on: &str) -> bool {
        self.partly(test.kind()) && self.fresh.iter().any(|(t, o)| *t == test && o == on)
    }

    /// The newest run has measured some tests of a section and left others as they were.
    fn partly(&self, kind: Kind) -> bool {
        let is_fresh = |place: &(Test, String)| self.fresh.contains(place);
        let mut known = self.latest.keys().filter(|(test, _)| test.kind() == kind);
        self.fresh.iter().any(|(test, _)| test.kind() == kind) && known.any(|place| !is_fresh(place))
    }

    /// The tests of a section that the newest run has measured, each once.
    pub fn ran_in(&self, kind: Kind) -> Vec<Test> {
        kind.tests().into_iter().filter(|test| self.fresh.iter().any(|(t, _)| t == test)).collect()
    }

    /// The same, where they stand between older numbers.
    pub fn new_in(&self, kind: Kind) -> Vec<Test> {
        if self.partly(kind) { self.ran_in(kind) } else { Vec::new() }
    }

    /// When the newest run was through with a section that has marks; 0 when there are none.
    pub fn newest(&self, kind: Kind) -> f64 {
        let fresh = self.fresh.iter().filter(|(test, _)| self.partly(kind) && test.kind() == kind);
        fresh.filter_map(|place| self.latest.get(place)).copied().fold(0.0, f64::max)
    }

    /// Whether a section calls for a look: some of its tests are new, or it is one of a few that ran.
    pub fn is_unseen(&self, kind: Kind) -> bool {
        const FEW: usize = 2;
        self.unseen.contains(&kind) && (self.sections <= FEW || self.partly(kind))
    }

    /// New results that nobody has looked at yet, over all sections.
    pub fn unseen(&self) -> usize {
        self.unseen.iter().filter(|kind| self.is_unseen(**kind)).map(|kind| self.ran_in(*kind).len()).sum()
    }

    /// The numbers of a section are not all from the same run.
    pub fn mixed(&self, kind: Kind) -> bool {
        let times = || self.latest.iter().filter(|((test, _), _)| test.kind() == kind).map(|(_, when)| *when);
        times().fold(f64::NEG_INFINITY, f64::max) - times().fold(f64::INFINITY, f64::min) > 60.0
    }

    /// All runs of a test on a device, oldest first.
    pub fn runs<'a: 'b, 'b>(&'a self, test: Test, on: &'b str) -> impl DoubleEndedIterator<Item = &'a Mark> + 'b {
        self.all.iter().filter(move |mark| mark.test == test && mark.on == on)
    }

    /// Where a test has run, the newest device first.
    pub fn devices(&self, test: Test) -> Vec<&str> {
        let mut devices: Vec<&str> = Vec::new();
        for mark in self.all.iter().rev().filter(|mark| mark.test == test) {
            if !devices.contains(&mark.on.as_str()) {
                devices.push(&mark.on);
            }
        }
        devices
    }

    /// The newest number of a test and the one before it that can be compared with it.
    pub fn last_two<'a>(&'a self, test: Test, on: &str) -> Option<(&'a Mark, Option<&'a Mark>)> {
        let mut runs = self.runs(test, on).rev();
        let newest = runs.next()?;
        Some((newest, runs.find(|mark| mark.how == newest.how)))
    }

    // ---- changes ----

    /// A run through so many sections begins: what the last one brought is no longer new.
    pub fn begin(&mut self, sections: usize) {
        self.fresh.clear();
        self.unseen.clear();
        self.sections = sections;
    }

    pub fn seen(&mut self, kind: Kind) {
        self.unseen.retain(|k| *k != kind);
    }

    /// A section is through. `ran` is what was measured, also without a result; `marks` are the numbers.
    pub fn add(&mut self, kind: Kind, ran: Vec<(Test, String)>, marks: Vec<Mark>) {
        if !ran.is_empty() && !self.unseen.contains(&kind) {
            self.unseen.push(kind);
        }
        self.fresh.extend(ran);
        for mark in marks {
            self.put(mark);
        }
        self.trim();
    }

    fn put(&mut self, mark: Mark) {
        self.latest.insert((mark.test, mark.on.clone()), mark.when);
        self.all.push(mark);
    }

    fn trim(&mut self) {
        let mut left: HashMap<(Test, String), usize> = HashMap::new();
        for mark in &self.all {
            *left.entry((mark.test, mark.on.clone())).or_default() += 1;
        }
        self.all.retain(|mark| match left.get_mut(&(mark.test, mark.on.clone())) {
            Some(count) if *count > KEEP => {
                *count -= 1;
                false
            }
            _ => true,
        });
    }

    // ---- the file ----

    pub fn load(results: &Results, previous: &Results) -> Marks {
        match std::fs::read_to_string(path()) {
            Ok(text) => Marks::parse(&text),
            Err(_) => Marks::from_results(results, previous),
        }
    }

    pub fn save(&self) {
        let new = path().with_extension("new");
        if std::fs::write(&new, self.text()).is_ok() {
            let _ = std::fs::rename(&new, path());
        }
    }

    fn text(&self) -> String {
        let mut out = format!("scenes={SCENES}\n");
        for mark in &self.all {
            out.push_str(&format!("{:.0}|{}|{}|{}|{}\n", mark.when, mark.test.key(), esc(&mark.on), mark.value, esc(&mark.how)));
        }
        out
    }

    fn parse(text: &str) -> Marks {
        let mut marks = Marks::default();
        // speeds of other scenes cannot be compared
        let same_scenes = text.lines().next().is_some_and(|line| line == format!("scenes={SCENES}"));
        for line in text.lines() {
            let fields: Vec<&str> = line.split('|').collect();
            let [when, key, on, value, how] = fields[..] else { continue };
            let Some(test) = Test::ALL.into_iter().find(|test| test.key() == key) else { continue };
            if let (Ok(when), Ok(value)) = (when.parse(), value.parse()) {
                if same_scenes || test.scene().is_none() {
                    marks.put(Mark { when, test, on: on.to_owned(), value, how: how.to_owned() });
                }
            }
        }
        marks
    }

    /// Before there was this file, only the last two runs were kept.
    fn from_results(results: &Results, previous: &Results) -> Marks {
        let mut marks = Marks::default();
        for test in Test::ALL {
            let before = previous.of(test);
            for (on, value) in results.of(test) {
                let was = before.iter().find(|(device, was)| *device == on && *was > 0.0).map(|(_, was)| *was);
                if let Some(was) = was {
                    marks.put(Mark { when: previous.when(test.kind(), &on), test, on: on.clone(), value: was, how: how(test, &on, previous) });
                }
                // the same number once more: the test was left out of the last run
                if value > 0.0 && was != Some(value) {
                    let how = how(test, &on, results);
                    marks.put(Mark { when: results.when(test.kind(), &on), test, on, value, how });
                }
            }
        }
        marks.all.sort_by(|a, b| a.when.total_cmp(&b.when));
        marks
    }
}

fn path() -> std::path::PathBuf {
    crate::settings::data_dir().join("benchmark-history.txt")
}

/// What has to be the same for two numbers of a test to mean the same.
fn how(test: Test, on: &str, results: &Results) -> String {
    let adapter = |name: &String| if name.is_empty() { "automatic route".to_owned() } else { name.clone() };
    let words = match test {
        // both use one thread
        Test::RamLatency | Test::CpuPrimes => None,
        Test::CpuPi => results.cpu.as_ref().map(|r| format!("{} s, {} threads", r.seconds, r.threads_of(test))),
        _ => match test.kind() {
            Kind::Cpu => results.cpu.as_ref().map(|r| format!("{} threads", r.threads_of(test))),
            Kind::Ram => results.ram.as_ref().map(|r| format!("{} threads", r.threads)),
            Kind::Storage => results.storage.iter().find(|r| r.volume == on).map(|r| format!("{} MB", r.file_mb)),
            Kind::Gpu => None,
            Kind::Lan => results.lan.as_ref().map(|r| adapter(&r.adapter)),
            Kind::Web => results.web.as_ref().map(|r| adapter(&r.adapter)),
        },
    };
    words.unwrap_or_default()
}

/// What the run of a section has measured: the chosen tests; after a stop or an error only those whose
/// number is another one than before.
pub fn measured(before: &Results, after: &Results, kind: Kind, o: &Options, volume: &str, stopped: bool) -> (Vec<(Test, String)>, Vec<Mark>) {
    let when = now_unix();
    let (mut ran, mut marks) = (Vec::new(), Vec::new());
    for test in kind.tests().into_iter().filter(|test| o.has(*test)) {
        let old = before.of(test);
        for (on, value) in after.of(test) {
            let elsewhere = kind == Kind::Storage && on != volume;
            let sure = !stopped && after.error(kind, &on).is_empty();
            let same = old.iter().any(|(device, was)| *device == on && *was == value);
            if elsewhere || (!sure && same) {
                continue;
            }
            ran.push((test, on.clone()));
            if value > 0.0 {
                let how = how(test, &on, after);
                marks.push(Mark { when, test, on, value, how });
            }
        }
    }
    (ran, marks)
}

#[cfg(test)]
mod tests {
    use super::super::{CpuResult, StorageResult, WebResult};
    use super::*;

    fn options(tests: &[Test]) -> Options {
        Options { pi_seconds: 30, gpu_seconds: 2.0, file_mb: 50, net_seconds: 8.0, down_streams: 4, up_streams: 2, threads: 4, tests: tests.iter().fold(0, |mask, test| mask | test.bit()) }
    }

    fn cpu(when: f64, rays: f64, triangles: f64) -> Results {
        let extras = vec![("render_mrays".to_owned(), rays), ("raster_mtris".to_owned(), triangles)];
        Results { cpu: Some(CpuResult { when, threads: 8, seconds: 30.0, multi_digits: 900, multi_gflops: 400.0, extras, ..CpuResult::default() }), ..Results::default() }
    }

    #[test]
    fn only_what_ran_is_new() {
        let (before, after) = (cpu(1000.0, 50.0, 14.0), cpu(5000.0, 55.0, 14.0));
        let o = options(&[Test::CpuRender]);
        let (ran, marks) = measured(&before, &after, Kind::Cpu, &o, "", false);
        assert_eq!(ran, [(Test::CpuRender, String::new())]);
        assert_eq!((marks.len(), marks[0].value, marks[0].how.clone()), (1, 55.0, "8 threads".to_owned()));

        let mut all = Marks::from_results(&before, &Results::default());
        all.begin(1);
        all.add(Kind::Cpu, ran, marks);
        assert_eq!(all.age(Test::CpuRender, ""), Some(Age::New));
        assert_eq!(all.age(Test::CpuRaster, ""), Some(Age::Old(1000.0)));
        assert_eq!(all.age(Test::CpuSort, ""), None);
        assert_eq!((all.new_in(Kind::Cpu), all.unseen(), all.is_unseen(Kind::Cpu)), (vec![Test::CpuRender], 1, true));
        assert!(all.mixed(Kind::Cpu));

        // looked at: the mark on the section goes, the badges on the results stay until the next run
        all.seen(Kind::Cpu);
        assert_eq!((all.unseen(), all.age(Test::CpuRender, "")), (0, Some(Age::New)));
        all.begin(1);
        assert!(matches!(all.age(Test::CpuRender, ""), Some(Age::Old(_))));
    }

    #[test]
    fn a_whole_section_needs_no_marks() {
        let (before, after) = (cpu(1000.0, 50.0, 14.0), cpu(5000.0, 55.0, 15.0));
        let everything = options(&Test::ALL);
        let old = Marks::from_results(&before, &Results::default());
        let run = |sections: usize| {
            let mut marks = old.clone();
            marks.begin(sections);
            let (ran, new) = measured(&before, &after, Kind::Cpu, &everything, "", false);
            marks.add(Kind::Cpu, ran, new);
            marks
        };
        let all = run(6);
        assert!(matches!(all.age(Test::CpuRender, ""), Some(Age::Old(when)) if when > 1000.0));
        assert_eq!((all.new_in(Kind::Cpu), all.unseen(), all.is_unseen(Kind::Cpu), all.newest(Kind::Cpu)), (vec![], 0, false, 0.0));
        assert!(!all.mixed(Kind::Cpu));
        // one section alone: its button says that something came, its lines carry no badges
        let one = run(1);
        assert!(one.is_unseen(Kind::Cpu) && one.unseen() > 0 && one.new_in(Kind::Cpu).is_empty());
    }

    #[test]
    fn a_stopped_run_counts_what_it_reached() {
        let (before, after) = (cpu(1000.0, 50.0, 14.0), cpu(5000.0, 55.0, 14.0));
        let o = options(&[Test::CpuRender, Test::CpuRaster, Test::CpuPi]);
        let (ran, _) = measured(&before, &after, Kind::Cpu, &o, "", true);
        assert_eq!(ran, [(Test::CpuRender, String::new())]);
        // through to the end: the same number of digits is a new result, too
        let (ran, _) = measured(&before, &after, Kind::Cpu, &o, "", false);
        assert_eq!(ran.len(), 3);
    }

    #[test]
    fn other_volumes_and_errors_bring_nothing_new() {
        let volume = |name: &str| StorageResult { when: 1.0, volume: name.to_owned(), file_mb: 50, seq_read_mbs: 3000.0, rand_read_iops: 9000.0, ..StorageResult::default() };
        let after = Results { storage: vec![volume("C:"), volume("D:")], ..Results::default() };
        let (ran, marks) = measured(&Results::default(), &after, Kind::Storage, &options(&[Test::StorageSeq]), "D:", false);
        assert_eq!((ran, marks[0].how.as_str()), (vec![(Test::StorageSeq, "D:".to_owned())], "50 MB"));

        let web = |error: &str| Results { web: Some(WebResult { when: 1.0, download_mbps: 80.0, error: error.to_owned(), ..WebResult::default() }), ..Results::default() };
        assert!(measured(&web(""), &web("no route"), Kind::Web, &options(&[Test::WebDownload]), "", false).0.is_empty());
    }

    #[test]
    fn the_file_brings_everything_back() {
        let mut marks = Marks::from_results(&cpu(2000.0, 55.0, 14.0), &cpu(1000.0, 50.0, 14.0));
        // the triangles were not counted again in the second run
        assert_eq!((marks.runs(Test::CpuRender, "").count(), marks.runs(Test::CpuRaster, "").count()), (2, 1));
        marks.put(Mark { when: 3000.0, test: Test::GpuAi, on: "NVIDIA T1200 Laptop GPU".to_owned(), value: 1.93, how: String::new() });
        let again = Marks::parse(&marks.text());
        assert_eq!((&again.all, &again.latest), (&marks.all, &marks.latest));
        assert_eq!(again.devices(Test::GpuAi), ["NVIDIA T1200 Laptop GPU"]);

        // new scenes: what was measured with them starts again
        let old = marks.text().replace(&format!("scenes={SCENES}"), "scenes=0");
        assert_eq!(Marks::parse(&old).all.len(), marks.all.iter().filter(|mark| mark.test.scene().is_none()).count());
    }

    #[test]
    fn only_equal_runs_are_compared() {
        let mut marks = Marks::default();
        for (when, value, how) in [(1.0, 100.0, "30 s"), (2.0, 50.0, "10 s"), (3.0, 110.0, "30 s")] {
            marks.put(Mark { when, test: Test::CpuPi, on: String::new(), value, how: how.to_owned() });
        }
        let (newest, before) = marks.last_two(Test::CpuPi, "").unwrap();
        assert_eq!((newest.value, before.map(|mark| mark.value)), (110.0, Some(100.0)));
        for i in 0..300 {
            marks.put(Mark { when: 10.0 + i as f64, test: Test::CpuPi, on: String::new(), value: 1.0, how: String::new() });
        }
        marks.trim();
        assert_eq!((marks.all.len(), marks.all[0].when), (KEEP, 110.0));
    }
}
