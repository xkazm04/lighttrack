//! The plan as text: one row per target, then what the numbers rest on.

use lighttrack_core::stats::{ALPHA, POWER};

use super::{Floor, Plan};
use crate::budget::{nominal_note, CostEstimate};

/// The first eight characters of a run id: enough to find it, short enough for a table.
fn short(id: &str) -> &str {
    id.char_indices().nth(8).map_or(id, |(i, _)| &id[..i])
}

fn floor(f: &Floor) -> String {
    match f {
        Floor::Predicted { power, from_run } => {
            let pts = power.detectable_drop * 100.0;
            let more = power
                .cases_for
                .get("0.05")
                .map_or(String::new(), |n| format!("; {n} cases would detect 5 pts"));
            format!(
                "{pts:.1} pts{more} (spread {:.3} from run {})",
                power.sd_paired,
                short(from_run)
            )
        }
        Floor::FirstPair { from_run } => format!(
            "unknown: run {} recorded no paired spread, this run would measure the first",
            short(from_run)
        ),
        Floor::NoBaseline => {
            "none: nothing to pair against, the verdict would be no_baseline".to_string()
        }
    }
}

/// The seat column of one estimate: how many calls a seat answers and their list price.
fn seat(c: &CostEstimate) -> String {
    if c.seat_calls == 0 {
        "-".to_string()
    } else {
        format!("{} call(s) ~${:.2}", c.seat_calls, c.seat_usd)
    }
}

pub(crate) fn text(p: &Plan) -> String {
    let judge = match &p.judge {
        Some(j) => format!("judge {j}"),
        None => "no judge model (every dimension is a mechanical check)".to_string(),
    };
    let mut out = format!(
        "plan: '{}': {} case(s) x {} target(s), {judge}, gen_samples={}, judge_samples={}\n\
         history: {}\n\n",
        p.name,
        p.n_cases,
        p.rows.len(),
        p.gen_samples,
        p.samples,
        p.history_from,
    );
    if p.rows.is_empty() {
        out.push_str(
            "  This benchmark has no target matrix (rubric mode): it judges stored outputs. The \
             cost pre-flight and the paired verdict a plan describes apply to compare runs.\n",
        );
        out.push_str("\nPlan only: no provider was called and nothing was written.\n");
        return out;
    }
    let width = p
        .rows
        .iter()
        .map(|r| r.label.chars().count())
        .max()
        .unwrap_or(0)
        .max("target".len());
    let seats: Vec<String> = p.rows.iter().map(|r| seat(&r.cost)).collect();
    let total_seat = seat(&p.total);
    let seat_width = seats
        .iter()
        .chain([&total_seat])
        .map(|s| s.chars().count())
        .max()
        .unwrap_or(0)
        .max("seat (list price)".len());
    let line = |label: &str, c: [&str; 4], floor: &str| {
        let [gens, judges, paid, seat] = c;
        format!(
            "  {label:<width$}  {gens:>11}  {judges:>11}  {paid:>9}  {seat:>seat_width$}  {floor}"
        )
        .trim_end()
        .to_string()
            + "\n"
    };
    out.push_str(&line(
        "target",
        [
            "generations",
            "judge calls",
            "paid est.",
            "seat (list price)",
        ],
        "detectable drop",
    ));
    let cells = |c: &CostEstimate, seat: &str| -> [String; 4] {
        [
            c.gen_calls.to_string(),
            c.judge_calls.to_string(),
            c.dollars(),
            seat.to_string(),
        ]
    };
    for (r, s) in p.rows.iter().zip(&seats) {
        let c = cells(&r.cost, s);
        out.push_str(&line(
            &r.label,
            c.each_ref().map(String::as_str),
            &floor(&r.floor),
        ));
    }
    let c = cells(&p.total, &total_seat);
    out.push_str(&line("total", c.each_ref().map(String::as_str), ""));
    out.push_str(&format!(
        "\n  Both cost columns assume {}: an order of magnitude, not an invoice.\n",
        nominal_note()
    ));
    if p.total.seat_calls > 0 {
        out.push_str(
            "  seat (list price): calls a subscription seat answers (`claude -p` with no API key, \
             the Codex CLI). They bill nothing and do not count against --max-cost; the figure \
             is what the same calls would cost at the price book's rate.\n",
        );
    }
    if !p.total.unpriced.is_empty() {
        let models: Vec<&str> = p.total.unpriced.iter().map(String::as_str).collect();
        out.push_str(&format!(
            "  No price book entry for {}: their share is $0 above, so the total is a lower bound.\n",
            models.join(", ")
        ));
    }
    out.push_str(&format!(
        "  detectable drop: the smallest true drop the paired verdict catches {:.0}% of the time, \
         tested at alpha {:.4} per target ({ALPHA} over {} target(s)). Predicted from the spread of \
         the run each target would pair against, assuming every planned case pairs.\n",
        POWER * 100.0,
        p.alpha,
        p.rows.len(),
    ));
    out.push_str(&if p.max_cost <= 0.0 {
        "  --max-cost 0: no cost ceiling.\n".to_string()
    } else if p.total.over(p.max_cost) {
        format!(
            "  --max-cost ${:.2}: the paid estimate exceeds it, so the run would be refused before \
             its first call.\n",
            p.max_cost
        )
    } else {
        format!(
            "  --max-cost ${:.2}: the paid estimate is within it.\n",
            p.max_cost
        )
    });
    out.push_str("\nPlan only: no provider was called and nothing was written.\n");
    out
}
