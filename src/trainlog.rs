//! Finds training progress in plain text: the tail of a log file or the terminal window
//! a job runs in. Understands tqdm bars, Keras, PyTorch Lightning, Hugging Face, YOLO,
//! "epoch 3/10 step 40/200 loss 0.12" style lines, JSON lines and CSV logs. Everything
//! shown comes out of that text; nothing is guessed from the GPU.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Points kept for the loss curve; older ones are thinned out.
const CURVE_POINTS: usize = 400;

/// Newest progress numbers found in the text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub epoch: Option<f64>,
    pub epochs: Option<f64>,
    pub step: Option<f64>,
    pub steps: Option<f64>,
    /// The steps go on counting when a new epoch begins: they are those of the whole run.
    pub steps_of_all: bool,
    pub loss: Option<f64>,
    /// Lowest training loss so far.
    pub best_loss: Option<f64>,
    /// Loss turned into NaN or infinity: the run is lost unless the code recovers.
    pub loss_broken: bool,
    /// Other numbers by name (validation loss, accuracy, learning rate …), newest value.
    pub metrics: Vec<(String, f64)>,
    /// Speed as the job prints it ("5.42 it/s").
    pub rate: String,
    /// Time left as the job prints it, and whether that covers the whole run or only the
    /// current bar.
    pub left_s: Option<f64>,
    pub left_is_total: bool,
    /// Text in front of the current progress bar ("Epoch 3/10", "Validation").
    pub phase: String,
    /// The line the newest numbers came from.
    pub line: String,
    /// (step or line number, loss)
    pub curve: Vec<(f32, f32)>,
}

impl Progress {
    /// Anything worth showing.
    pub fn found(&self) -> bool {
        self.epoch.is_some() || self.step.is_some() || self.loss.is_some()
    }
    /// Share of the current bar or epoch that is done.
    pub fn step_fraction(&self) -> Option<f64> {
        match (self.step, self.steps) {
            (Some(done), Some(total)) if total > 0.0 => Some((done / total).clamp(0.0, 1.0)),
            _ => None,
        }
    }
    /// Share of the whole run that is done, as far as the text tells.
    pub fn fraction(&self) -> Option<f64> {
        let step = self.step_fraction();
        match (self.epoch, self.epochs) {
            (Some(epoch), Some(epochs)) if epochs > 0.0 => {
                // Hugging Face counts epochs continuously and its bar covers the whole run
                if epoch.fract().abs() > 1e-9 || self.steps_of_all {
                    return Some(step.unwrap_or(epoch / epochs).clamp(0.0, 1.0));
                }
                let inside = if self.validating() { 1.0 } else { step.unwrap_or(0.0) };
                Some((((epoch - 1.0).max(0.0) + inside) / epochs).clamp(0.0, 1.0))
            }
            // an epoch number without a total: the bar only covers this epoch
            (Some(_), None) if step.is_some() && !self.left_is_total => None,
            _ => step,
        }
    }
    pub fn validating(&self) -> bool {
        let phase = self.phase.to_ascii_lowercase();
        ["valid", "eval", "test", "sanity", "infer", "predict"].iter().any(|w| phase.contains(w)) || phase == "val"
    }
    fn set_metric(&mut self, name: &str, value: f64) {
        if let Some(entry) = self.metrics.iter_mut().find(|(n, _)| n == name) {
            entry.1 = value;
        } else if self.metrics.len() < 10 {
            self.metrics.push((name.to_owned(), value));
        }
    }
    fn set_loss(&mut self, value: f64) {
        if !value.is_finite() {
            self.loss_broken = true;
            self.loss = Some(value);
            return;
        }
        self.loss_broken = false;
        self.loss = Some(value);
        self.best_loss = Some(self.best_loss.map_or(value, |b| b.min(value)));
    }
}

// ---- small text tools ----------------------------------------------------------

/// Removes terminal colour codes and other control characters.
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else if c == '\t' {
            out.push(' ');
        } else if !c.is_control() {
            out.push(c);
        }
    }
    out
}

/// Number at the start of `text` ("0.123", "1e-4", "12,345", "nan"); returns the value and
/// the bytes it took.
fn number(text: &str) -> Option<(f64, usize)> {
    let bytes = text.as_bytes();
    let mut i = 0;
    let negative = bytes.first() == Some(&b'-');
    if negative || bytes.first() == Some(&b'+') {
        i += 1;
    }
    for word in ["nan", "infinity", "inf"] {
        if text.len() >= i + word.len() && text.is_char_boundary(i + word.len()) && text[i..i + word.len()].eq_ignore_ascii_case(word) {
            let end = i + word.len();
            if bytes.get(end).map(|b| b.is_ascii_alphanumeric()).unwrap_or(false) {
                return None;
            }
            return Some((if word == "nan" { f64::NAN } else if negative { f64::NEG_INFINITY } else { f64::INFINITY }, end));
        }
    }
    let start = i;
    let mut digits = String::new();
    while i < bytes.len() {
        match bytes[i] {
            b'0'..=b'9' => digits.push(bytes[i] as char),
            // thousands separator: exactly three digits follow and no fourth
            b',' if !digits.is_empty()
                && !digits.contains('.')
                && i + 3 < bytes.len()
                && bytes[i + 1..i + 4].iter().all(|b| b.is_ascii_digit())
                && !bytes.get(i + 4).map(|b| b.is_ascii_digit()).unwrap_or(false) => {}
            b'.' if !digits.contains('.') && bytes.get(i + 1).map(|b| b.is_ascii_digit()).unwrap_or(false) => digits.push('.'),
            _ => break,
        }
        i += 1;
    }
    if i == start || digits.is_empty() {
        return None;
    }
    if matches!(bytes.get(i), Some(b'e') | Some(b'E')) {
        let mut j = i + 1;
        if matches!(bytes.get(j), Some(b'-') | Some(b'+')) {
            j += 1;
        }
        let from = j;
        while bytes.get(j).map(|b| b.is_ascii_digit()).unwrap_or(false) {
            j += 1;
        }
        if j > from {
            digits.push_str(&text[i..j]);
            i = j;
        }
    }
    let value: f64 = digits.parse().ok()?;
    Some((if negative { -value } else { value }, i))
}

/// tqdm shortens large counts: "1.20k", "3.4M".
fn scaled_number(text: &str) -> Option<(f64, usize)> {
    let (value, len) = number(text)?;
    let scale = match text.as_bytes().get(len) {
        Some(b'k') => 1e3,
        Some(b'M') => 1e6,
        Some(b'G') => 1e9,
        _ => return Some((value, len)),
    };
    if text.as_bytes().get(len + 1).map(|b| b.is_ascii_alphabetic()).unwrap_or(false) {
        return Some((value, len));
    }
    Some((value * scale, len + 1))
}

/// "1:02:03", "02:03", "1 day, 2:03:04", "1h 2m", "12m30s", "45s", "3.5h".
fn duration(text: &str) -> Option<f64> {
    let text = text.trim().trim_start_matches(['~', '=', ':', ' ']);
    let mut rest = text;
    let mut total = 0.0;
    let mut any = false;
    for _ in 0..5 {
        let Some((value, len)) = number(rest) else { break };
        if !value.is_finite() || value < 0.0 {
            return None;
        }
        let after = &rest[len..];
        if after.starts_with(':') {
            // clock form
            let mut parts = vec![value];
            let mut tail = after;
            while let Some(stripped) = tail.strip_prefix(':') {
                let (v, l) = number(stripped)?;
                parts.push(v);
                tail = &stripped[l..];
            }
            total += parts.iter().fold(0.0, |acc, v| acc * 60.0 + v);
            return Some(total);
        }
        let unit = after.trim_start();
        let word: String = unit.chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase();
        let factor = match word.as_str() {
            "d" | "day" | "days" => 86_400.0,
            "h" | "hr" | "hrs" | "hour" | "hours" => 3600.0,
            "m" | "min" | "mins" | "minute" | "minutes" => 60.0,
            "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
            _ => break,
        };
        total += value * factor;
        any = true;
        rest = unit[word.len()..].trim_start_matches([',', ' ']);
    }
    any.then_some(total)
}

fn word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Skips what stands between a name and its value: quotes, colon, equals sign, brackets.
fn skip_to_value(text: &str) -> &str {
    text.trim_start_matches([' ', '"', '\'', ':', '=', '[', '(', '#', '|'])
}

/// Value of the first of `names` that appears as a word of its own; the matched name and
/// the text after the number come along.
fn value_of<'a>(line: &'a str, lower: &str, names: &[&'static str]) -> Option<(&'static str, f64, &'a str)> {
    for name in names {
        let mut from = 0;
        while let Some(at) = lower.get(from..).and_then(|t| t.find(name)) {
            let start = from + at;
            let end = start + name.len();
            from = end;
            let before = start.checked_sub(1).map(|i| lower.as_bytes()[i]);
            let after = lower.as_bytes().get(end).copied();
            if before.map(|b| word_char(b) || b == b'/' || b == b'-' || b == b'.').unwrap_or(false) || after.map(word_char).unwrap_or(false) {
                continue;
            }
            let Some(rest) = line.get(end..) else { continue };
            let gap = skip_to_value(rest);
            if rest.len() - gap.len() > 6 {
                continue;
            }
            if let Some((value, len)) = number(gap) {
                return Some((*name, value, &gap[len..]));
            }
        }
    }
    None
}

/// "/ 10", "of 10" or "] / 10" after a number.
fn total_after(rest: &str) -> Option<(f64, &str)> {
    let rest = rest.trim_start_matches([' ', ']', ')']);
    let tail = rest.strip_prefix('/').or_else(|| rest.strip_prefix("of "))?;
    let tail = tail.trim_start_matches([' ', '[', '(']);
    let (total, len) = scaled_number(tail)?;
    Some((total, &tail[len..]))
}

// ---- one line --------------------------------------------------------------------

const EPOCH_WORDS: &[&str] = &["epoch", "ep"];
const STEP_WORDS: &[&str] = &["global_step", "global step", "step", "iteration", "iter", "batch", "it", "steps", "iters"];
const TOTAL_EPOCH_WORDS: &[&str] = &["num epochs", "num_epochs", "max_epochs", "n_epochs", "total_epochs", "total epochs", "num_train_epochs", "epochs"];
const TOTAL_STEP_WORDS: &[&str] = &["total optimization steps", "max_steps", "total_steps", "total steps", "num_steps", "max_iters"];
const METRIC_WORDS: &[&str] = &[
    "accuracy", "acc", "top1", "top5", "dice", "iou", "miou", "mean_iou", "map50-95", "map50", "map", "f1", "auc", "auroc", "psnr", "ssim", "mae", "mse", "rmse", "r2",
    "precision", "recall", "bleu", "wer", "cer", "perplexity", "ppl", "reward", "lr", "learning_rate", "grad_norm",
];
const VALID_PREFIXES: &[&str] = &["val", "valid", "validation", "eval", "evaluation", "test", "dev"];
const MAIN_PREFIXES: &[&str] = &["", "train", "training", "total", "avg", "average", "mean", "running", "batch", "epoch", "cur", "current"];
const RATE_UNITS: &[&str] = &[
    "it/s", "it/sec", "iter/s", "iters/s", "steps/s", "step/s", "batch/s", "batches/s", "img/s", "imgs/s", "images/s", "images/sec", "samples/s", "samples/sec", "sample/s",
    "examples/s", "frames/s", "fps", "tokens/s", "tok/s", "videos/s", "clips/s", "s/it", "s/iter", "s/step", "ms/step", "s/batch", "s/img", "s/video",
];

/// Takes everything one line of output says into `p`; true when it said something.
fn read_line(raw: &str, p: &mut Progress) -> bool {
    let line = plain(raw);
    let line = line.trim();
    if line.len() < 3 || line.len() > 4000 {
        return false;
    }
    let lower = line.to_ascii_lowercase();
    let mut hit = false;

    // progress bar: "Epoch 3/10:  45%|####   | 450/1000 [01:23<01:41,  5.42it/s, loss=0.12]"
    let bar = tqdm_bar(line);
    if let Some(bar) = &bar {
        p.step = Some(bar.done);
        p.steps = Some(bar.total);
        p.rate = bar.rate.clone();
        p.left_s = bar.left_s;
        p.left_is_total = false;
        p.phase = bar.phase.clone();
        hit = true;
    }

    // epoch
    if let Some((_, value, rest)) = value_of(line, &lower, EPOCH_WORDS) {
        if value >= 0.0 && value < 1e6 {
            p.epoch = Some(value);
            hit = true;
            if let Some((total, _)) = total_after(rest) {
                if total >= value {
                    p.epochs = Some(total);
                }
            }
            // "Epoch: [3][450/1000]"
            if bar.is_none() {
                if let Some(inner) = rest.trim_start_matches([']', ' ']).strip_prefix('[') {
                    if let Some((step, len)) = number(inner.trim_start()) {
                        if let Some((steps, _)) = total_after(&inner.trim_start()[len..]) {
                            p.step = Some(step);
                            p.steps = Some(steps);
                        }
                    }
                }
            }
        }
    }
    // announced totals
    if let Some((_, value, _)) = value_of(line, &lower, TOTAL_EPOCH_WORDS) {
        if value >= 1.0 && value < 1e6 {
            p.epochs = Some(value);
            hit = true;
        }
    }
    if let Some((_, value, _)) = value_of(line, &lower, TOTAL_STEP_WORDS) {
        if value >= 1.0 {
            p.steps = Some(value);
            hit = true;
        }
    }

    // step, unless a bar already gave the exact count
    if bar.is_none() {
        if let Some((_, value, rest)) = value_of(line, &lower, STEP_WORDS) {
            if value >= 0.0 && !rest.starts_with('/') || total_after(rest).is_some() {
                p.step = Some(value);
                hit = true;
                if let Some((total, _)) = total_after(rest) {
                    if total >= value && total > 1.0 {
                        p.steps = Some(total);
                    }
                }
            }
        } else if let Some((done, total)) = leading_fraction(line) {
            // Keras: "123/469 [=====>....] - ETA: 12s - loss: 0.31", or "[12/200] file.mp4"
            p.step = Some(done);
            p.steps = Some(total);
            p.phase.clear();
            hit = true;
        }
        if let Some(rate) = printed_rate(&lower) {
            p.rate = rate;
        }
        for word in ["eta", "remaining", "time left", "left"] {
            if let Some(at) = lower.find(word) {
                let bounded = at == 0 || !word_char(lower.as_bytes()[at - 1]);
                let tail = line.get(at + word.len()..).unwrap_or("");
                if bounded && !tail.as_bytes().first().map(|b| word_char(*b)).unwrap_or(false) {
                    if let Some(seconds) = duration(skip_to_value(tail)) {
                        p.left_s = Some(seconds);
                        // Keras prints the rest of the epoch, trainers such as mmdetection the rest of the run
                        p.left_is_total = leading_fraction(line).is_none();
                        hit = true;
                        break;
                    }
                }
            }
        }
    }

    // loss values and other numbers
    if read_losses(line, &lower, p) {
        hit = true;
    }
    for name in METRIC_WORDS {
        for prefix in ["val_", "valid_", "test_", "eval_", "train_", ""] {
            let key = format!("{prefix}{name}");
            if !lower.contains(&key) {
                continue;
            }
            if let Some(value) = plain_value(line, &lower, &key) {
                if value.is_finite() {
                    let shown = match *name {
                        "learning_rate" => "lr".to_owned(),
                        "acc" => format!("{prefix}accuracy"),
                        _ => key,
                    };
                    p.set_metric(&shown.replace('_', " "), value);
                    hit = true;
                }
                break;
            }
        }
    }
    if hit {
        p.line = line.chars().take(400).collect();
    }
    hit
}

/// Value written after `key` when `key` stands on its own.
fn plain_value(line: &str, lower: &str, key: &str) -> Option<f64> {
    let mut from = 0;
    while let Some(at) = lower.get(from..).and_then(|t| t.find(key)) {
        let start = from + at;
        let end = start + key.len();
        from = end;
        let before_ok = start == 0 || !(word_char(lower.as_bytes()[start - 1]) || matches!(lower.as_bytes()[start - 1], b'-' | b'.'));
        let after_ok = !lower.as_bytes().get(end).map(|b| word_char(*b) || *b == b'/' || *b == b'-').unwrap_or(false);
        if !before_ok || !after_ok {
            continue;
        }
        let rest = line.get(end..)?;
        let gap = skip_to_value(rest);
        if rest.len() == gap.len() || rest.len() - gap.len() > 6 {
            continue;
        }
        if let Some((value, _)) = number(gap) {
            return Some(value);
        }
    }
    None
}

/// Every "... loss ... number" of the line, sorted into training loss, validation loss and
/// named partial losses.
fn read_losses(line: &str, lower: &str, p: &mut Progress) -> bool {
    let mut hit = false;
    let mut from = 0;
    let mut partial: Option<f64> = None;
    let mut main_found = false;
    while let Some(at) = lower.get(from..).and_then(|t| t.find("loss")) {
        let start = from + at;
        let mut end = start + 4;
        from = end;
        let bytes = lower.as_bytes();
        if bytes.get(end).map(|b| b.is_ascii_alphabetic()).unwrap_or(false) {
            continue; // "lossless", "losses"
        }
        // "loss_total", "loss/train": the suffix belongs to the name
        while bytes.get(end).map(|b| word_char(*b) || *b == b'/').unwrap_or(false) {
            end += 1;
        }
        let suffix = lower[start + 4..end].trim_matches(['_', '/']).to_owned();
        // the word glued to the front ("val_loss", "train/loss") or standing right before it
        let mut head = start;
        while head > 0 && (word_char(bytes[head - 1]) || matches!(bytes[head - 1], b'/' | b'-')) {
            head -= 1;
        }
        let mut prefix = lower[head..start].trim_matches(['_', '/', '-']).to_owned();
        if prefix.is_empty() && head > 0 && bytes[head - 1] == b' ' {
            let word_end = head - 1;
            let mut word_start = word_end;
            while word_start > 0 && word_char(bytes[word_start - 1]) {
                word_start -= 1;
            }
            let word = &lower[word_start..word_end];
            if VALID_PREFIXES.contains(&word) || (MAIN_PREFIXES.contains(&word) && !word.is_empty()) {
                prefix = word.to_owned();
            }
        }
        let Some(rest) = line.get(end..) else { continue };
        let mut gap = skip_to_value(rest);
        if let Some(stripped) = gap.strip_prefix("is ") {
            gap = stripped;
        }
        if rest.len() == gap.len() || rest.len() - gap.len() > 8 {
            continue;
        }
        let Some((value, _)) = number(gap) else { continue };
        let kind = if prefix.is_empty() { suffix.as_str() } else { prefix.as_str() };
        if VALID_PREFIXES.contains(&kind) || kind.starts_with("val_") || kind.starts_with("eval_") {
            p.set_metric("val loss", value);
        } else if MAIN_PREFIXES.contains(&kind) {
            if !main_found {
                p.set_loss(value);
                main_found = true;
            }
        } else {
            p.set_metric(&format!("{} loss", kind.replace(['_', '/'], " ")), value);
            partial = partial.or(Some(value));
        }
        hit = true;
    }
    if !main_found {
        // only named parts ("box loss", "cls loss"): the first one stands in for the curve
        if let (Some(value), None) = (partial, p.loss) {
            p.set_loss(value);
        }
    }
    hit
}

struct Bar {
    done: f64,
    total: f64,
    rate: String,
    left_s: Option<f64>,
    phase: String,
}

/// tqdm layout: `<text>: 45%|███  | 450/1000 [01:23<01:41, 5.42it/s, extra]`.
fn tqdm_bar(line: &str) -> Option<Bar> {
    for (open, _) in line.match_indices('[') {
        let inside = &line[open + 1..];
        let close = inside.find(']').unwrap_or(inside.len());
        let inside = &inside[..close];
        let Some((elapsed, rest)) = inside.split_once('<') else { continue };
        if duration(elapsed).is_none() || !elapsed.contains(':') {
            continue;
        }
        let mut parts = rest.split(',');
        let left = parts.next().unwrap_or("").trim();
        let rate = parts.next().unwrap_or("").trim().to_owned();
        // file downloads ("5.2M/100M [00:01<00:20, 5.2MB/s]") are not training
        if rate.ends_with("B/s") {
            return None;
        }
        let head = line[..open].trim_end();
        let start = head.rfind([' ', '|']).map(|i| i + 1).unwrap_or(0);
        let (done, total) = head[start..].split_once('/')?;
        let (done, _) = scaled_number(done)?;
        let (total, _) = scaled_number(total)?;
        if total <= 0.0 {
            return None;
        }
        let before = &head[..start];
        let phase = match before.find('%') {
            Some(percent) => before[..percent].trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ' || c == '.').trim_end_matches(':').trim(),
            None => "",
        };
        return Some(Bar {
            done,
            total,
            rate: if rate.starts_with('?') { String::new() } else { spaced_rate(&rate) },
            left_s: if left.starts_with('?') { None } else { duration(left) },
            phase: phase.chars().take(60).collect(),
        });
    }
    None
}

/// "5.42it/s" -> "5.42 it/s"
fn spaced_rate(rate: &str) -> String {
    match number(rate) {
        Some((_, len)) => format!("{} {}", &rate[..len], rate[len..].trim_start()),
        None => rate.to_owned(),
    }
}

fn printed_rate(lower: &str) -> Option<String> {
    for unit in RATE_UNITS {
        let mut from = 0;
        while let Some(at) = lower.get(from..).and_then(|t| t.find(unit)) {
            let start = from + at;
            let end = start + unit.len();
            from = end;
            if lower.as_bytes().get(end).map(|b| word_char(*b)).unwrap_or(false) {
                continue;
            }
            let head = lower[..start].trim_end();
            let from_number = head.rfind(|c: char| !(c.is_ascii_digit() || c == '.')).map(|i| i + head[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1)).unwrap_or(0);
            if let Some((value, len)) = number(&head[from_number..]) {
                if from_number + len == head.len() && value > 0.0 {
                    return Some(format!("{} {}", &head[from_number..], unit));
                }
            }
        }
    }
    None
}

/// "123/469 ..." or "[12/200] ..." at the start of a line.
fn leading_fraction(line: &str) -> Option<(f64, f64)> {
    let text = line.trim_start_matches(['[', '(', ' ']);
    let (done, len) = number(text)?;
    let rest = text[len..].trim_start();
    let rest = rest.strip_prefix('/')?.trim_start();
    let (total, len) = number(rest)?;
    let next = rest[len..].chars().next();
    // not a date (12/23/2026) and not a path
    let ends_well = matches!(next, None | Some(' ') | Some(']') | Some(')') | Some(':') | Some(',') | Some('|'));
    (ends_well && done.fract() == 0.0 && total.fract() == 0.0 && done >= 0.0 && total >= done && total >= 2.0).then_some((done, total))
}

// ---- a text that grows ---------------------------------------------------------------

/// Column layout of a CSV log.
#[derive(Clone, Debug)]
struct Csv {
    separator: char,
    columns: Vec<String>,
}

/// Collects progress from lines as they arrive.
#[derive(Clone, Debug, Default)]
pub struct Reader {
    pub progress: Progress,
    csv: Option<Csv>,
    lines: u64,
    last_step: Option<f32>,
    /// The step at which a new epoch began, until the next step tells whether the count starts again.
    turned: Option<f64>,
}

impl Reader {
    /// Feeds one line; true when it changed the progress.
    pub fn line(&mut self, line: &str) -> bool {
        self.lines += 1;
        let before = self.progress.loss;
        let (epoch, step) = (self.progress.epoch, self.progress.step);
        if self.csv.is_none() && self.lines <= 5 {
            self.csv = csv_header(line);
            if self.csv.is_some() {
                return false;
            }
        }
        let hit = match &self.csv {
            Some(csv) => csv_row(&csv.clone(), line, &mut self.progress),
            None => read_line(line, &mut self.progress),
        };
        if hit {
            if self.progress.epoch > epoch && epoch.is_some() {
                self.turned = step;
            }
            if let (Some(at), Some(now)) = (self.turned, self.progress.step) {
                if now != at {
                    self.progress.steps_of_all = now > at;
                    self.turned = None;
                }
            }
            if let Some(loss) = self.progress.loss.filter(|l| l.is_finite()) {
                // a progress bar repeats its last loss many times: only new values make a point
                if before != Some(loss) {
                    self.push_loss(loss as f32);
                }
            }
        }
        hit
    }

    fn push_loss(&mut self, loss: f32) {
        // position on the axis: the running step where it keeps growing, else a counter
        let step = match (self.progress.epoch, self.progress.step, self.progress.steps) {
            (Some(e), Some(s), Some(n)) if n > 0.0 && !self.progress.steps_of_all => (((e - 1.0).max(0.0)) * n + s) as f32,
            (Some(_), Some(s), Some(_)) => s as f32,
            (None, Some(s), _) => s as f32,
            (Some(e), None, _) => e as f32,
            _ => 0.0,
        };
        let x = match self.last_step {
            Some(last) if step <= last => last + 1.0,
            _ => step,
        };
        self.last_step = Some(x);
        let curve = &mut self.progress.curve;
        curve.push((x, loss));
        if curve.len() > CURVE_POINTS {
            // keep every second of the older half, so the newest part stays detailed
            let half = curve.len() / 2;
            let mut index = 0;
            curve.retain(|_| {
                index += 1;
                index > half || index % 2 == 1
            });
        }
    }

    pub fn text(&mut self, text: &str) -> bool {
        let mut hit = false;
        for line in text.split(['\n', '\r']) {
            if !line.trim().is_empty() {
                hit |= self.line(line);
            }
        }
        hit
    }
}

fn csv_header(line: &str) -> Option<Csv> {
    let line = line.trim().trim_start_matches('\u{feff}');
    if line.starts_with('{') || line.chars().any(|c| c == '%') {
        return None;
    }
    let lower = line.to_ascii_lowercase();
    if !(lower.contains("loss") || lower.contains("epoch")) {
        return None;
    }
    for separator in [',', ';', '\t'] {
        let columns: Vec<String> = lower.split(separator).map(|c| c.trim().trim_matches('"').to_owned()).collect();
        let names = columns.iter().all(|c| c.is_empty() || (number(c).is_none() && !c.contains(' ') || c.len() < 24 && !c.contains(':') && !c.contains('=') && number(c).is_none()));
        if columns.len() >= 2 && names && columns.iter().any(|c| c.contains("loss") || c == "epoch") {
            return Some(Csv { separator, columns });
        }
    }
    None
}

fn csv_row(csv: &Csv, line: &str, p: &mut Progress) -> bool {
    let cells: Vec<&str> = line.trim().split(csv.separator).collect();
    if cells.len() < 2 || cells.len() > csv.columns.len() + 2 {
        return false;
    }
    let mut hit = false;
    let mut main = false;
    for (column, cell) in csv.columns.iter().zip(&cells) {
        let Some((value, _)) = number(cell.trim().trim_matches('"')) else { continue };
        let base = column.rsplit(['/', '.']).next().unwrap_or(column);
        let validation = VALID_PREFIXES.iter().any(|v| column.starts_with(&format!("{v}_")) || column.starts_with(&format!("{v}/")));
        if column == "epoch" {
            p.epoch = Some(value);
        } else if matches!(base, "step" | "steps" | "iter" | "iteration" | "global_step") {
            p.step = Some(value);
        } else if column.contains("loss") {
            if validation {
                p.set_metric("val loss", value);
            } else if !main {
                p.set_loss(value);
                main = true;
            } else {
                p.set_metric(&column.replace(['_', '/'], " "), value);
            }
        } else if METRIC_WORDS.iter().any(|m| base == *m || base.ends_with(&format!("_{m}"))) {
            p.set_metric(&column.replace(['_', '/'], " "), value);
        } else {
            continue;
        }
        hit = true;
    }
    if hit {
        p.line = line.trim().chars().take(400).collect();
    }
    hit
}

// ---- log files -------------------------------------------------------------------------

/// Follows a growing log file.
pub struct Tail {
    pub path: PathBuf,
    offset: u64,
    utf16: bool,
    /// Half a character at the end of the last read.
    carry: Vec<u8>,
    /// Last line, still without a line break.
    partial: String,
    pub reader: Reader,
}

impl Tail {
    pub fn new(path: PathBuf) -> Self {
        Self { path, offset: 0, utf16: false, carry: Vec::new(), partial: String::new(), reader: Reader::default() }
    }

    /// Reads what was added since the last call; true when it contained progress.
    pub fn poll(&mut self) -> std::io::Result<bool> {
        const FIRST_READ: u64 = 4 << 20;
        const MAX_READ: u64 = 2 << 20;
        let mut file = std::fs::File::open(&self.path)?;
        let size = file.metadata()?.len();
        if size < self.offset {
            // rewritten by a new run
            *self = Self::new(self.path.clone());
        }
        if size == self.offset {
            // progress bars end without a line break: read the last line once it stops growing
            let rest = std::mem::take(&mut self.partial);
            return Ok(!rest.is_empty() && self.reader.text(&rest));
        }
        if self.offset == 0 {
            let mut head = vec![0u8; size.min(8192) as usize];
            file.read_exact(&mut head)?;
            // Windows PowerShell writes redirected output as UTF-16
            self.utf16 = head.starts_with(&[0xFF, 0xFE]) || (head.len() > 8 && head[1] == 0 && head[3] == 0 && head[5] == 0);
            if size > FIRST_READ {
                // the start (CSV header, announced totals), then only the last part
                let text = self.decode(&head);
                self.reader.text(&text);
                self.carry.clear();
                self.offset = (size - FIRST_READ) & !1;
            }
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let limit = if self.offset == 0 || self.reader.lines < 50 { FIRST_READ + 8192 } else { MAX_READ };
        let mut bytes = Vec::new();
        file.take(limit).read_to_end(&mut bytes)?;
        self.offset += bytes.len() as u64;
        let mut data = std::mem::take(&mut self.carry);
        data.extend_from_slice(&bytes);
        let mut text = std::mem::take(&mut self.partial);
        text.push_str(&self.decode(&data));
        // an unfinished last line waits for the next read (half a number would be a wrong number)
        let cut = text.rfind(['\n', '\r']).map(|i| i + 1).unwrap_or(0);
        let (whole, rest) = text.split_at(cut);
        let mut hit = self.reader.text(whole);
        if rest.len() < 8192 {
            self.partial = rest.to_owned();
        } else {
            hit |= self.reader.text(rest);
        }
        Ok(hit)
    }

    fn decode(&mut self, data: &[u8]) -> String {
        if self.utf16 {
            let even = data.len() & !1;
            self.carry = data[even..].to_vec();
            let units: Vec<u16> = data[..even].chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
            String::from_utf16_lossy(&units).trim_start_matches('\u{feff}').to_owned()
        } else {
            String::from_utf8_lossy(data).trim_start_matches('\u{feff}').to_owned()
        }
    }
}

/// Log files of a job that is running: text files in its working folder and the usual
/// output folders below it that were written since the job started and just now.
/// Newest first. Only names, sizes and times are looked at here.
pub fn find_logs(folder: &Path, started_unix: f64) -> Vec<PathBuf> {
    const EXTENSIONS: [&str; 6] = ["log", "txt", "out", "csv", "jsonl", "err"];
    const SKIP: [&str; 13] =
        ["node_modules", "site-packages", ".git", "__pycache__", "venv", ".venv", "env", "windows", "program files", "program files (x86)", "appdata", "$recycle.bin", "data"];
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut queue = vec![(folder.to_path_buf(), 0u32)];
    let mut looked = 0usize;
    let started = SystemTime::UNIX_EPOCH + Duration::from_secs_f64((started_unix - 5.0).max(0.0));
    let fresh = SystemTime::now() - Duration::from_secs(20 * 60);
    while let Some((dir, depth)) = queue.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            looked += 1;
            if looked > 20_000 {
                break;
            }
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if kind.is_dir() {
                let skip = SKIP.contains(&name.as_str()) || (name.starts_with('.') && name != ".logs") || name.contains("venv");
                if depth < 3 && !skip {
                    queue.push((entry.path(), depth + 1));
                }
                continue;
            }
            let path = entry.path();
            let known = path.extension().map(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x))).unwrap_or(false);
            if !known {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let Ok(modified) = meta.modified() else { continue };
            if modified >= started && modified >= fresh && meta.len() > 0 && meta.len() < 2 << 30 {
                found.push((modified, path));
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, p)| p).take(12).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Progress {
        let mut r = Reader::default();
        r.text(text);
        r.progress
    }

    #[test]
    fn tqdm_with_epochs() {
        let p = read("Epoch 3/10:  45%|####5     | 450/1000 [01:23<01:41,  5.42it/s, loss=0.123, acc=0.91]");
        assert_eq!((p.epoch, p.epochs), (Some(3.0), Some(10.0)));
        assert_eq!((p.step, p.steps), (Some(450.0), Some(1000.0)));
        assert_eq!(p.rate, "5.42 it/s");
        assert_eq!(p.left_s, Some(101.0));
        assert_eq!(p.loss, Some(0.123));
        assert_eq!(p.phase, "Epoch 3/10");
        assert!((p.fraction().unwrap() - 0.245).abs() < 1e-9);
        assert!(p.metrics.iter().any(|(n, v)| n == "accuracy" && *v == 0.91));
    }

    #[test]
    fn tqdm_large_counts_and_slow_steps() {
        let p = read(" 12%|#2        | 1.20k/10.0k [1:02:03<7:35:02, 3.10s/it]");
        assert_eq!((p.step, p.steps), (Some(1200.0), Some(10_000.0)));
        assert_eq!(p.rate, "3.10 s/it");
        assert_eq!(p.left_s, Some(7.0 * 3600.0 + 35.0 * 60.0 + 2.0));
        assert!((p.fraction().unwrap() - 0.12).abs() < 1e-9);
    }

    #[test]
    fn downloads_are_not_training() {
        assert!(!read("model.safetensors:  52%|#####  | 5.20G/10.0G [01:01<00:55, 87.0MB/s]").found());
    }

    #[test]
    fn keras() {
        let p = read("Epoch 2/5\n123/469 [======>.......] - ETA: 12s - loss: 0.3124 - accuracy: 0.9012 - val_loss: 0.4\n");
        assert_eq!((p.epoch, p.epochs), (Some(2.0), Some(5.0)));
        assert_eq!((p.step, p.steps), (Some(123.0), Some(469.0)));
        assert_eq!(p.loss, Some(0.3124));
        assert_eq!(p.left_s, Some(12.0));
        assert!(!p.left_is_total);
        assert!(p.metrics.iter().any(|(n, v)| n == "val loss" && *v == 0.4));
    }

    #[test]
    fn imagenet_style() {
        let p = read("Epoch: [3][450/1000]  Time 0.123 (0.150)  Loss 1.2345 (1.4000)  Acc@1 65.0");
        assert_eq!(p.epoch, Some(3.0));
        assert_eq!((p.step, p.steps), (Some(450.0), Some(1000.0)));
        assert_eq!(p.loss, Some(1.2345));
    }

    #[test]
    fn hugging_face() {
        let p = read("  Num Epochs = 3\n  Total optimization steps = 1,500\n{'loss': 0.5123, 'grad_norm': 1.2, 'learning_rate': 4.9e-05, 'epoch': 0.53}\n");
        assert_eq!(p.epochs, Some(3.0));
        assert_eq!(p.steps, Some(1500.0));
        assert_eq!(p.epoch, Some(0.53));
        assert_eq!(p.loss, Some(0.5123));
        assert!(p.metrics.iter().any(|(n, v)| n == "lr" && (*v - 4.9e-5).abs() < 1e-12));
    }

    #[test]
    fn plain_lines() {
        let p = read("iter 450: loss 2.3456, time 12.30ms, mfu 3.1%");
        assert_eq!(p.step, Some(450.0));
        assert_eq!(p.loss, Some(2.3456));
        let p = read("2026-12-23 12:00:01 epoch 3 of 10 | step 20/200 | train loss: 0.5 | val loss: 0.7 | eta: 1 day, 2:03:04");
        assert_eq!((p.epoch, p.epochs), (Some(3.0), Some(10.0)));
        assert_eq!((p.step, p.steps), (Some(20.0), Some(200.0)));
        assert_eq!(p.loss, Some(0.5));
        assert_eq!(p.left_s, Some(86_400.0 + 2.0 * 3600.0 + 3.0 * 60.0 + 4.0));
        assert!(p.left_is_total);
        let p = read("[17/1277] video_0017.avi  dice 0.913");
        assert_eq!((p.step, p.steps), (Some(17.0), Some(1277.0)));
        assert!(p.metrics.iter().any(|(n, _)| n == "dice"));
    }

    #[test]
    fn dates_and_paths_are_not_progress() {
        assert!(!read("12/23/2026 12:00 starting").found());
        assert!(!read("saved to runs/exp12/weights").found());
        assert!(!read("lossless compression 12").found());
    }

    #[test]
    fn nan_loss() {
        let p = read("epoch 2 step 5 loss: nan");
        assert!(p.loss_broken);
        assert!(!read("epoch 2 step 5 loss: nan\nepoch 2 step 6 loss: 0.4").loss_broken);
    }

    #[test]
    fn csv_and_json() {
        let p = read("epoch,train/box_loss,val/box_loss,lr/pg0\n1,1.5,1.7,0.01\n2,1.2,1.4,0.009\n");
        assert_eq!(p.epoch, Some(2.0));
        assert_eq!(p.loss, Some(1.2));
        assert_eq!(p.curve.len(), 2);
        let p = read("{\"epoch\": 3, \"step\": 450, \"loss\": 0.25, \"val_loss\": 0.5}");
        assert_eq!((p.epoch, p.step, p.loss), (Some(3.0), Some(450.0), Some(0.25)));
    }

    #[test]
    fn steps_of_one_epoch_or_of_the_whole_run() {
        let log = |of_all: bool| {
            let mut reader = Reader::default();
            for epoch in 1..=3u32 {
                for step in [50, 100] {
                    let (step, steps) = if of_all { ((epoch - 1) * 100 + step, 400) } else { (step, 100) };
                    reader.line(&format!("Epoch {epoch}/4 | step {step}/{steps} | loss {:.5}", 1.0 / (epoch * 1000 + step) as f32));
                }
            }
            reader.progress
        };
        let (all, one) = (log(true), log(false));
        assert_eq!((all.steps_of_all, one.steps_of_all), (true, false));
        // three of four epochs are done either way
        assert_eq!((all.fraction(), one.fraction()), (Some(0.75), Some(0.75)));
        let places = |p: &Progress| p.curve.iter().map(|(x, _)| *x).collect::<Vec<f32>>();
        assert_eq!(places(&all), [50.0, 100.0, 150.0, 200.0, 250.0, 300.0]);
        assert_eq!(places(&one), places(&all));
        // the new epoch has a line of its own, before the first step of it
        let mut reader = Reader::default();
        reader.text("Epoch 1/3\nstep 100/300 loss 0.9\nEpoch 2/3\nstep 150/300 loss 0.8\n");
        assert_eq!((reader.progress.steps_of_all, reader.progress.fraction()), (true, Some(0.5)));
    }

    #[test]
    fn curve_is_thinned() {
        let mut r = Reader::default();
        for i in 0..5000 {
            r.line(&format!("step {i} loss {}", 5000 - i));
        }
        assert!(r.progress.curve.len() <= CURVE_POINTS);
        assert_eq!(r.progress.curve.last().unwrap().0, 4999.0);
        assert_eq!(r.progress.best_loss, Some(1.0));
    }

    #[test]
    fn utf16_log_from_powershell() {
        let path = std::env::temp_dir().join("pulse-trainlog-utf16.log");
        let mut bytes = vec![0xFF, 0xFE];
        for unit in "epoch 1/2 loss: 0.5\r\nepoch 2/2 loss: 0.25\r\n".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(&path, bytes).unwrap();
        let mut tail = Tail::new(path.clone());
        assert!(tail.poll().unwrap());
        assert_eq!(tail.reader.progress.loss, Some(0.25));
        assert_eq!(tail.reader.progress.epoch, Some(2.0));
        let _ = std::fs::remove_file(path);
    }
}
