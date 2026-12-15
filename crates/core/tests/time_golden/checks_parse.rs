//! Parse verdicts: which strings each parser accepts, the instant it maps them to, and the exact
//! error text it rejects the rest with (that text reaches API error bodies).

use serde_json::Value;

use crate::{instant, iut, load, rows, s, Report};

fn want(v: &Value) -> Result<(i64, u32), String> {
    match v.get("ok") {
        Some(ok) => Ok(iut::parts(instant(ok))),
        None => Err(s(&v["err"]).to_string()),
    }
}

fn got(r: Result<iut::T, String>) -> Result<(i64, u32), String> {
    r.map(iut::parts)
}

#[test]
fn every_parser_accepts_and_rejects_exactly_what_chrono_did() {
    let doc = load("parse.json");
    let mut r = Report::default();
    for row in rows(&doc) {
        let input = s(&row["input"]);
        r.check(
            &format!("rfc3339 {input:?}"),
            got(iut::parse_rfc3339(input)),
            want(&row["rfc3339"]),
        );
        r.check(
            &format!("from_str {input:?}"),
            got(iut::from_str(input)),
            want(&row["from_str"]),
        );
        let doc = serde_json::to_string(input).expect("string");
        r.check(
            &format!("serde {input:?}"),
            got(iut::serde_from(&doc)),
            want(&row["serde"]),
        );
        let date_want = match row["date"].get("ok") {
            Some(ok) => Ok(s(ok).to_string()),
            None => Err(s(&row["date"]["err"]).to_string()),
        };
        r.check(
            &format!("date {input:?}"),
            iut::parse_date(input),
            date_want,
        );
    }
    r.finish("parse.json");
}

#[test]
fn non_string_json_is_refused_with_chrono_s_message() {
    let doc = load("serde.json");
    let mut r = Report::default();
    for row in rows(&doc) {
        let d = s(&row["doc"]);
        r.check(
            &format!("serde {d}"),
            got(iut::serde_from(d)),
            want(&row["result"]),
        );
        let opt_want = match row["option"].get("ok") {
            Some(ok) if ok.is_null() => Ok(None),
            Some(ok) => Ok(Some(iut::parts(instant(ok)))),
            None => Err(s(&row["option"]["err"]).to_string()),
        };
        let opt_got = iut::serde_opt_from(d).map(|o| o.map(iut::parts));
        r.check(&format!("serde Option {d}"), opt_got, opt_want);
    }
    r.finish("serde.json");
}

#[test]
fn a_stored_string_round_trips_as_chrono_s_did() {
    // Storage invariant, end to end: what `fmt_ts` wrote is read back and rewritten byte for byte
    // wherever chrono managed that, and refused with chrono's message where it did not (the
    // strict parser takes four-digit years only, so a row past 9999 does not read back).
    let doc = load("instants.json");
    let mut r = Report::default();
    for row in rows(&doc) {
        let rt = &row["round_trip"];
        let stored = s(&row["storage"]);
        let want_str = |v: &Value| match v.get("ok") {
            Some(ok) => Ok(s(ok).to_string()),
            None => Err(s(&v["err"]).to_string()),
        };
        let back = iut::parse_rfc3339(stored).map(iut::storage);
        r.check(
            &format!("{stored} via rfc3339"),
            back,
            want_str(&rt["storage_rfc3339"]),
        );
        let back = iut::from_str(stored).map(iut::storage);
        r.check(
            &format!("{stored} via from_str"),
            back,
            want_str(&rt["storage_from_str"]),
        );
        let wire = s(&row["json"]);
        let back = iut::serde_from(wire).map(iut::json);
        r.check(
            &format!("{wire} via serde"),
            back,
            want_str(&rt["json_serde"]),
        );
    }
    r.finish("instants.json round trip");
}
