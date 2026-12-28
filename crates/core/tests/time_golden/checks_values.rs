//! Renderings and integer views of single instants, constructors and constants, durations.

use crate::{
    delta, i, instant, iut, load, opt_delta, opt_instant, rows, s, show_d, show_t, u, Report,
};

#[test]
fn every_instant_renders_as_chrono_did() {
    let doc = load("instants.json");
    let mut r = Report::default();
    for row in rows(&doc) {
        let name = s(&row["name"]);
        let t = instant(row);
        r.check(
            &format!("{name} parts"),
            iut::parts(t),
            (i(&row["secs"]), u(&row["nanos"])),
        );
        r.check(
            &format!("{name} storage"),
            iut::storage(t),
            s(&row["storage"]).to_string(),
        );
        r.check(
            &format!("{name} json"),
            iut::json(t),
            s(&row["json"]).to_string(),
        );
        r.check(
            &format!("{name} rfc3339"),
            iut::rfc3339(t),
            s(&row["rfc3339"]).to_string(),
        );
        for (key, want) in row["opts"].as_object().expect("opts") {
            let (label, z) = key.split_once('/').expect("label/z");
            let got = iut::rfc3339_opts(t, label, z == "true");
            r.check(&format!("{name} opts {key}"), got, s(want).to_string());
        }
        r.check(
            &format!("{name} display"),
            iut::display(t),
            s(&row["display"]).to_string(),
        );
        r.check(
            &format!("{name} debug"),
            iut::debug(t),
            s(&row["debug"]).to_string(),
        );
        r.check(
            &format!("{name} timestamp"),
            iut::parts(t).0,
            i(&row["timestamp"]),
        );
        r.check(&format!("{name} millis"), iut::millis(t), i(&row["millis"]));
        r.check(&format!("{name} micros"), iut::micros(t), i(&row["micros"]));
        r.check(
            &format!("{name} nanos_total"),
            iut::nanos_total(t),
            row["nanos_total"].as_i64(),
        );
        r.check(
            &format!("{name} subsec"),
            iut::parts(t).1,
            u(&row["subsec_nanos"]),
        );
        r.check(
            &format!("{name} date"),
            iut::date(t),
            s(&row["date"]).to_string(),
        );
        r.check(
            &format!("{name} date fmt"),
            iut::date_format(t),
            s(&row["date_format"]).to_string(),
        );
        r.check(
            &format!("{name} start_of_day"),
            show_t(iut::start_of_day(t)),
            show_t(opt_instant(&row["start_of_day"])),
        );
        for (f, want) in row["formats"].as_object().expect("formats") {
            r.check(
                &format!("{name} format {f}"),
                iut::format(t, f),
                s(want).to_string(),
            );
        }
    }
    r.finish("instants.json");
}

#[test]
fn constructors_and_constants_match_chrono() {
    let doc = load("constructors.json");
    let mut r = Report::default();
    for row in rows(&doc["from_timestamp"]) {
        let (secs, nanos) = (i(&row["secs"]), u(&row["nanos"]));
        let got = iut::from_parts(secs, nanos);
        r.check(
            &format!("from_timestamp({secs}, {nanos})"),
            show_t(got),
            show_t(opt_instant(&row["result"])),
        );
    }
    for row in rows(&doc["from_millis"]) {
        let ms = i(&row["ms"]);
        r.check(
            &format!("from_millis({ms})"),
            show_t(iut::from_millis(ms)),
            show_t(opt_instant(&row["result"])),
        );
    }
    for row in rows(&doc["from_nanos"]) {
        let ns = i(&row["ns"]);
        r.check(
            &format!("from_nanos({ns})"),
            iut::parts(iut::from_nanos(ns)),
            iut::parts(instant(&row["result"])),
        );
    }
    for row in rows(&doc["ymd_hms"]) {
        let a = |k: &str| row[k].as_i64().expect(k);
        let (y, m, d) = (a("y") as i32, a("m") as u32, a("d") as u32);
        let (h, mi, sec) = (a("h") as u32, a("mi") as u32, a("s") as u32);
        let case = format!("{y}-{m}-{d} {h}:{mi}:{sec}");
        r.check(
            &format!("{case} ymd_hms"),
            show_t(iut::ymd_hms(y, m, d, h, mi, sec)),
            show_t(opt_instant(&row["result"])),
        );
        r.check(
            &format!("{case} date"),
            iut::date_ymd(y, m, d),
            row["date"].as_str().map(str::to_string),
        );
        r.check(
            &format!("{case} and_hms"),
            show_t(iut::and_hms(y, m, d, h, mi, sec)),
            show_t(opt_instant(&row["and_hms"])),
        );
    }
    let c = &doc["consts"];
    r.check(
        "MIN_UTC",
        iut::parts(iut::min_utc()),
        iut::parts(instant(&c["min_utc"])),
    );
    r.check(
        "MAX_UTC",
        iut::parts(iut::max_utc()),
        iut::parts(instant(&c["max_utc"])),
    );
    r.check(
        "UNIX_EPOCH",
        iut::parts(iut::unix_epoch()),
        iut::parts(instant(&c["unix_epoch"])),
    );
    r.check(
        "default",
        iut::parts(iut::default()),
        iut::parts(instant(&c["default"])),
    );
    r.finish("constructors.json");
}

#[test]
fn durations_construct_convert_and_render_as_chrono_did() {
    let doc = load("durations.json");
    let mut r = Report::default();
    for row in rows(&doc["ctors"]) {
        let (unit, v) = (s(&row["unit"]), i(&row["value"]));
        r.check(
            &format!("{unit}({v})"),
            show_d(iut::ctor(unit, v)),
            show_d(opt_delta(&row["result"])),
        );
    }
    for row in rows(&doc["values"]) {
        let d = delta(row);
        let case = format!("{:?}", iut::d_parts(d));
        let nums = [
            "num_days",
            "num_hours",
            "num_minutes",
            "num_seconds",
            "num_milliseconds",
        ];
        let want: Vec<i64> = nums.iter().map(|k| i(&row[*k])).collect();
        r.check(&format!("{case} nums"), iut::d_nums(d).to_vec(), want);
        r.check(
            &format!("{case} micros/nanos"),
            iut::d_micros_nanos(d),
            (
                row["num_microseconds"].as_i64(),
                row["num_nanoseconds"].as_i64(),
            ),
        );
        r.check(
            &format!("{case} display"),
            iut::d_display(d),
            s(&row["display"]).to_string(),
        );
        r.check(
            &format!("{case} abs"),
            iut::d_parts(iut::d_abs(d)),
            iut::d_parts(delta(&row["abs"])),
        );
        r.check(
            &format!("{case} neg"),
            iut::d_parts(iut::d_neg(d)),
            iut::d_parts(delta(&row["neg"])),
        );
        let want_std = (!row["to_std"].is_null()).then(|| {
            std::time::Duration::new(
                row["to_std"]["secs"].as_u64().expect("secs"),
                u(&row["to_std"]["nanos"]),
            )
        });
        r.check(&format!("{case} to_std"), iut::d_to_std(d), want_std);
        r.check(
            &format!("{case} is_zero"),
            iut::d_is_zero(d),
            row["is_zero"].as_bool().expect("bool"),
        );
    }
    for row in rows(&doc["from_std"]) {
        let std = std::time::Duration::new(row["secs"].as_u64().expect("secs"), u(&row["nanos"]));
        r.check(
            &format!("from_std({std:?})"),
            show_d(iut::d_from_std(std)),
            show_d(opt_delta(&row["result"])),
        );
    }
    for row in rows(&doc["sums"]) {
        let (a, b) = (delta(&row["a"]), delta(&row["b"]));
        let case = format!("{:?} {:?}", iut::d_parts(a), iut::d_parts(b));
        r.check(
            &format!("{case} +"),
            show_d(iut::d_add(a, b)),
            show_d(opt_delta(&row["add"])),
        );
        r.check(
            &format!("{case} -"),
            show_d(iut::d_sub(a, b)),
            show_d(opt_delta(&row["sub"])),
        );
    }
    r.finish("durations.json");
}
