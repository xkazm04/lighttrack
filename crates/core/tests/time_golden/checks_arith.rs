//! Arithmetic and calendar semantics: instant ± duration at every bound, instant − instant around
//! leap seconds, ordering, and day buckets moved by a duration.

use std::cmp::Ordering;

use crate::{delta, i, instant, iut, load, opt_instant, rows, show_t, Report};

/// The overflow panics this file provokes on purpose would otherwise print one backtrace line
/// each. Only those are silenced; any other panic still reaches the default hook.
fn quiet_overflow_panics() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        if !msg.contains("overflowed") {
            default(info);
        }
    }));
}

#[test]
fn instant_plus_and_minus_a_duration_match_chrono() {
    quiet_overflow_panics();
    let doc = load("arith.json");
    let mut r = Report::default();
    for row in rows(&doc["add"]) {
        let (t, d) = (instant(&row["t"]), delta(&row["d"]));
        let case = format!("{:?} {:?}", iut::parts(t), iut::d_parts(d));
        let want_add = opt_instant(&row["add"]);
        r.check(
            &format!("{case} +"),
            show_t(iut::add(t, d)),
            show_t(want_add),
        );
        r.check(
            &format!("{case} -"),
            show_t(iut::sub(t, d)),
            show_t(opt_instant(&row["sub"])),
        );
        // The operator panics exactly where the checked form says None.
        let op = std::panic::catch_unwind(|| iut::add_op(t, d)).ok();
        r.check(&format!("{case} + operator"), show_t(op), show_t(want_add));
    }
    r.finish("arith.json add");
}

#[test]
fn instant_minus_instant_and_ordering_match_chrono() {
    let doc = load("arith.json");
    let mut r = Report::default();
    for row in rows(&doc["since"]) {
        let (a, b) = (instant(&row["a"]), instant(&row["b"]));
        let case = format!("{:?} - {:?}", iut::parts(a), iut::parts(b));
        let want = iut::d_parts(delta(&row["d"]));
        r.check(
            &format!("{case} since"),
            iut::d_parts(iut::since(a, b)),
            want,
        );
        r.check(
            &format!("{case} operator"),
            iut::d_parts(iut::sub_op(a, b)),
            want,
        );
        let cmp = match i(&row["cmp"]) {
            -1 => Ordering::Less,
            0 => Ordering::Equal,
            _ => Ordering::Greater,
        };
        r.check(&format!("{case} cmp"), a.cmp(&b), cmp);
        r.check(&format!("{case} eq"), a == b, cmp == Ordering::Equal);
    }
    r.finish("arith.json since");
}

#[test]
fn a_day_bucket_moved_by_a_duration_matches_chrono() {
    let doc = load("arith.json");
    let mut r = Report::default();
    for row in rows(&doc["date_add"]) {
        let (t, d) = (instant(&row["from"]), delta(&row["d"]));
        let case = format!("{} + {:?}", iut::date(t), iut::d_parts(d));
        let want = row["result"].as_str().map(str::to_string);
        r.check(&case, iut::date_add(t, d), want);
    }
    r.finish("arith.json date_add");
}
