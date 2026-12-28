//! Fitting a transcript into a length limit without hiding that anything was cut.
//!
//! The first request and the final answer are what a judge cannot do without, so they are kept
//! whole while they fit. Everything else shares what is left: the longest parts are cut first and
//! to one common length, and when even that is not enough, parts are removed from the middle.

/// One printed block: what comes before the text (step heading, speaker) and the text.
#[derive(Debug, Clone, Default)]
pub(super) struct Part {
    pub(super) step: usize,
    pub(super) head: String,
    pub(super) body: String,
    /// The first request or the final answer.
    pub(super) pinned: bool,
}

/// Shortest a part is cut to before whole parts are removed instead. Below this a part says
/// nothing a reader could use.
const MIN_BODY: usize = 160;
/// Room kept for the note a cut leaves inside a part, and for the note a removed range leaves.
const CUT_NOTE: usize = 44;
const GAP_NOTE: usize = 100;

impl Part {
    fn body_len(&self) -> usize {
        self.body.chars().count()
    }

    /// Everything the part prints besides its body: the heading and the newline after it.
    fn frame(&self) -> usize {
        self.head.chars().count() + 1
    }
}

pub(super) fn whole(parts: &[Part]) -> String {
    let mut s = String::new();
    for p in parts {
        s.push_str(&p.head);
        s.push_str(&p.body);
        s.push('\n');
    }
    s
}

/// The parts within `max` characters, and how many of them were cut or removed.
pub(super) fn fit(parts: &[Part], max: usize) -> (String, usize) {
    let lens: Vec<usize> = parts.iter().map(Part::body_len).collect();
    let frames: Vec<usize> = parts.iter().map(Part::frame).collect();
    if lens.iter().chain(&frames).sum::<usize>() <= max {
        return (whole(parts), 0);
    }
    let sum = |of: &[usize], pick: &dyn Fn(usize) -> bool| -> usize {
        (0..parts.len()).filter(|&i| pick(i)).map(|i| of[i]).sum()
    };
    let is_pin = |i: usize| parts[i].pinned;
    let pins: Vec<usize> = (0..parts.len())
        .filter(|&i| is_pin(i))
        .map(|i| lens[i])
        .collect();
    let pin_frames = sum(&frames, &is_pin);
    // The notes that removed ranges leave come out of the limit too: three at most, since two
    // pinned parts split what is removed into three ranges.
    let notes = (3 * GAP_NOTE).min(max / 4);
    let whole_pins = pins.iter().sum::<usize>();
    let pin_cap = if whole_pins + pin_frames + notes <= max {
        usize::MAX
    } else {
        common_cap(&pins, (max * 3 / 4).saturating_sub(pin_frames))
    };
    let pin_bodies: usize = pins.iter().map(|l| (*l).min(pin_cap)).sum();

    let kept = keep(
        parts,
        &lens,
        &frames,
        max.saturating_sub(pin_frames + pin_bodies),
        notes,
    );
    let gaps = (0..parts.len())
        .filter(|&i| !kept[i] && (i == 0 || kept[i - 1]))
        .count();
    let others: Vec<usize> = (0..parts.len())
        .filter(|&i| kept[i] && !is_pin(i))
        .map(|i| lens[i])
        .collect();
    let taken = gaps * GAP_NOTE + sum(&frames, &|i| kept[i]) + pin_bodies;
    let cap = common_cap(&others, max.saturating_sub(taken));

    let (mut out, mut touched, mut i) = (String::new(), 0, 0);
    while i < parts.len() {
        if !kept[i] {
            let end = (i..parts.len()).find(|&j| kept[j]).unwrap_or(parts.len());
            touched += end - i;
            out.push_str(&gap_note(
                &parts[i..end],
                lens[i..end].iter().sum::<usize>(),
            ));
            i = end;
            continue;
        }
        let p = &parts[i];
        out.push_str(&p.head);
        let cap = if p.pinned { pin_cap } else { cap };
        if lens[i] > cap {
            touched += 1;
            out.push_str(&cut(&p.body, lens[i], cap));
        } else {
            out.push_str(&p.body);
        }
        out.push('\n');
        i += 1;
    }
    // A limit smaller than the headings themselves: the promise is on the length.
    if out.chars().count() > max {
        out = out.chars().take(max).collect();
    }
    (out, touched)
}

/// Which parts stay: all of them when each fits at its shortest, else the pinned ones plus as many
/// from both ends as fit, so what is removed is the middle.
fn keep(parts: &[Part], lens: &[usize], frames: &[usize], room: usize, notes: usize) -> Vec<bool> {
    let least = |i: usize| frames[i] + lens[i].min(MIN_BODY);
    let others: usize = (0..parts.len())
        .filter(|&i| !parts[i].pinned)
        .map(least)
        .sum();
    if others <= room {
        return vec![true; parts.len()];
    }
    let mut kept: Vec<bool> = parts.iter().map(|p| p.pinned).collect();
    let mut left = room.saturating_sub(notes);
    let (mut lo, mut hi) = (0, parts.len());
    let mut from_start = true;
    while lo < hi {
        let i = if from_start { lo } else { hi - 1 };
        if !kept[i] {
            if least(i) > left {
                break;
            }
            left -= least(i);
            kept[i] = true;
        }
        if from_start {
            lo += 1;
        } else {
            hi -= 1;
        }
        from_start = !from_start;
    }
    kept
}

/// The longest length every body can be cut to so that together they fit `room`.
fn common_cap(lens: &[usize], room: usize) -> usize {
    let used = |cap: usize| lens.iter().map(|l| (*l).min(cap)).sum::<usize>();
    let (mut lo, mut hi) = (0, lens.iter().copied().max().unwrap_or(0));
    if used(hi) <= room {
        return hi;
    }
    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        if used(mid) <= room {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// The start and the end of `body`, with the cut said between them.
fn cut(body: &str, len: usize, cap: usize) -> String {
    let left = cap.saturating_sub(CUT_NOTE);
    let front = left * 2 / 3;
    let start: String = body.chars().take(front).collect();
    let end: String = body.chars().skip(len - (left - front)).collect();
    format!("{start} [... {} characters removed ...] {end}", len - left)
}

fn gap_note(removed: &[Part], chars: usize) -> String {
    let steps = match (removed.first(), removed.last()) {
        (Some(a), Some(b)) if a.step != b.step => format!("steps {} to {}", a.step, b.step),
        (Some(a), _) => format!("step {}", a.step),
        _ => String::new(),
    };
    format!(
        "[... {} parts of {steps} removed, {chars} characters ...]\n",
        removed.len()
    )
}
