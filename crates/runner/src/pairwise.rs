//! Pairwise comparison: round-robin A-vs-B preference judging across a benchmark's targets, printed
//! *alongside* the per-target scorecard table. Each unordered target pair is judged per case with the
//! order-debiased engine judge; results roll up into a win/loss/tie matrix and a win-rate ranking.
//! Non-goals: Elo / Bradley-Terry rating math, UI.

use anyhow::Result;
use serde_json::{json, Value};

use lighttrack_core::{BenchTarget, Benchmark, BenchmarkCase, ModelPriceRow, Rubric, ScoreKind};
use lighttrack_engine::{
    run_pairwise_accounted, same_family, Determinism, EngineConfig, PairwiseWinner,
};

use crate::cli::Cli;
use crate::gen_report::{self, CellGen};
use crate::http::post;
use crate::targets::ResolvedTarget;
use crate::util::{parallel_map, price_gen_cost, stamp_determinism};

/// A target's round-robin standing.
#[derive(Clone, Default)]
struct Standing {
    wins: u32,
    losses: u32,
    ties: u32,
    /// How many of `ties` were forced by the order swap disagreeing, not agreed by the judge. They
    /// stay inside `ties` (a flip is honestly a tie), but a standing made mostly of them rests on
    /// far fewer decisive observations than its win rate suggests, so the split travels with it.
    positional_ties: u32,
    /// Scheduled games this target never played: a candidate on either side failed to generate, or
    /// the judge failed an order. Outside the win rate by construction, and counted per target here
    /// because they are not spread evenly - a target that fails its hard cases is ranked on its
    /// easy ones, and the win rate renders identically to one earned over the full round-robin.
    excluded: u32,
}

impl Standing {
    fn games(&self) -> u32 {
        self.wins + self.losses + self.ties
    }
    /// Win rate with ties as half-wins; 0.5 when a target played no games.
    fn win_rate(&self) -> f64 {
        let g = self.games();
        if g == 0 {
            0.5
        } else {
            (self.wins as f64 + 0.5 * self.ties as f64) / g as f64
        }
    }
}

/// One generated candidate for a (target, case) cell.
struct GenCell {
    output: Option<String>,
    cost: f64,
    tokens: u64,
    /// How reproducible this candidate was. `None` when generation failed.
    determinism: Option<Determinism>,
    /// Attempts and schema guarantee, for the per-target generation report.
    gen: Option<CellGen>,
}

/// The expected answer a pairwise judge may see. Its criteria come from the rubric, so the rubric's
/// `hide_expected` holds here as it does in the rubric prompts.
fn shown<'a>(rubric: &Option<Rubric>, expected: Option<&'a str>) -> Option<&'a str> {
    expected.filter(|_| !rubric.as_ref().is_some_and(|r| r.hide_expected))
}

/// Judge criteria for the pairwise prompt: the structured rubric's dimensions, else the freeform text.
fn criteria_of(rubric: &Option<Rubric>, bench: &Benchmark) -> Option<String> {
    let text = match rubric {
        Some(r) => r
            .dimensions
            .iter()
            .map(|d| format!("{} ({})", d.key, d.description))
            .collect::<Vec<_>>()
            .join("; "),
        None => bench.rubric.clone(),
    };
    (!text.is_empty()).then_some(text)
}

fn label_of(t: &BenchTarget) -> String {
    t.label
        .clone()
        .unwrap_or_else(|| format!("{}/{}", t.provider, t.model))
}

/// Run the round-robin pairwise phase and print the matrix + ranking. `jp`/`jm` are the judge
/// provider/model; `jobs` bounds concurrency across cells and games.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_pairwise_matrix(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    bench: &Benchmark,
    cases: &[BenchmarkCase],
    targets: &[ResolvedTarget],
    rubric: &Option<Rubric>,
    prices: &[ModelPriceRow],
    jp: &str,
    jm: &str,
    jobs: usize,
) -> Result<()> {
    if targets.len() < 2 {
        println!("\nPAIRWISE: need ≥2 targets to compare; skipping.");
        return Ok(());
    }
    let labels: Vec<String> = targets.iter().map(|r| label_of(&r.target)).collect();
    // Self-preference control (BENCHMARK_FRAMEWORK §3): targets judged by their own model family.
    // Warned and recorded on the run, never fatal — pairwise with a neutral judge is the documented
    // remedy, and this is what tells an operator they don't have one.
    let self_preference: Vec<String> = targets
        .iter()
        .zip(&labels)
        .filter(|(r, _)| same_family(jp, jm, &r.target.family_provider(), &r.target.model))
        .map(|(_, l)| l.clone())
        .collect();
    if !self_preference.is_empty() {
        eprintln!(
            "  warning: SELF-PREFERENCE — judge {jp}/{jm} shares a model family with {}; their \
             win-rates are biased upward. Use a judge from a different family before publishing.",
            self_preference.join(", ")
        );
    }
    // Minted before any judging so every game posted below is run-scoped even if the run post fails.
    let run_id = lighttrack_core::new_id();
    let criteria = criteria_of(rubric, bench);
    let (n_t, n_c) = (targets.len(), cases.len());
    println!(
        "\nPAIRWISE (round-robin, order-debiased): {n_t} targets × {n_c} case(s), judge={jp}/{jm}"
    );

    // Pre-flight cost gate. The full round-robin is `round_robin_games` games and each game is TWO
    // judge calls (both A/B orders, for debias), so the call count jumps super-linearly in targets:
    // 4→8 targets is ~4.7× the spend for a 2× target list, and nothing downstream warns before the
    // first call is paid for. Surface the number and refuse to start an oversized sweep.
    let max_possible = round_robin_games(n_t, n_c);
    let judge_calls = 2 * max_possible;
    let dollar_hint = match price_gen_cost(prices, jp, jm, Some(1500), Some(400)) {
        c if c > 0.0 => format!(
            " (~${:.2} at ~1.5k/0.4k tokens per call)",
            c * judge_calls as f64
        ),
        _ => String::new(),
    };
    println!(
        "  cost pre-flight: up to {max_possible} games ⇒ ~{judge_calls} judge calls{dollar_hint}"
    );
    if max_possible > cli.max_games {
        println!(
            "  ABORT (pairwise): {max_possible} games exceeds --max-games {}. Re-run with \
             --max-games {max_possible} to proceed, or reduce targets/cases.",
            cli.max_games
        );
        return Ok(());
    }

    // 1. Generate one candidate per (target, case) cell, in parallel — PINNED (temperature 0 + the
    // fixed seed) exactly like the judge. Pairwise's whole output is "B beats A"; if the candidates
    // are redrawn every run, that verdict cannot be reproduced no matter how deterministic the
    // judging of it was.
    let cells: Vec<GenCell> = parallel_map(n_t * n_c, jobs, |idx| {
        let (ti, ci) = (idx / n_c, idx % n_c);
        let rt = &targets[ti];
        let t = &rt.target;
        // PINNED (temperature 0 + the fixed seed) where the target has knobs to pin, and generating
        // from the RESOLVED prompt — a pairwise verdict about a version has to be about that
        // version's content.
        match rt.generate(
            engine,
            &cases[ci].input,
            cases[ci].expected.as_deref(),
            true,
        ) {
            Ok(g) => GenCell {
                cost: g.cost_usd.unwrap_or_else(|| {
                    price_gen_cost(
                        prices,
                        &t.provider,
                        &t.model,
                        g.input_tokens,
                        g.output_tokens,
                    )
                }),
                tokens: g.input_tokens.unwrap_or(0) + g.output_tokens.unwrap_or(0),
                determinism: Some(g.determinism),
                gen: Some(CellGen::of(&g)),
                output: Some(g.output),
            },
            Err(e) => {
                eprintln!("  gen error [{}, case {}]: {e}", labels[ti], ci + 1);
                GenCell {
                    output: None,
                    cost: 0.0,
                    tokens: 0,
                    determinism: None,
                    gen: None,
                }
            }
        }
    });
    let mut gen_cost = 0.0;
    let mut gen_tokens = 0u64;
    let mut gen_determinism: Option<Determinism> = None;
    for c in &cells {
        gen_cost += c.cost;
        gen_tokens += c.tokens;
        if let Some(d) = c.determinism {
            gen_determinism = Some(gen_determinism.map_or(d, |prev| prev.weakest(d)));
        }
    }
    let generation = gen_report::by_target(
        &labels,
        &cells.iter().map(|c| c.gen).collect::<Vec<_>>(),
        n_c,
    );
    let output = |ti: usize, ci: usize| cells[ti * n_c + ci].output.as_deref();

    // 2. Enumerate games (case, i, j) for each unordered pair with both candidates present. A game
    // with a candidate missing cannot be played, and is kept as `excluded` rather than vanishing.
    let mut games: Vec<(usize, usize, usize)> = Vec::new();
    let mut excluded: Vec<(usize, usize, usize)> = Vec::new();
    for ci in 0..n_c {
        for i in 0..n_t {
            for j in (i + 1)..n_t {
                if output(i, ci).is_some() && output(j, ci).is_some() {
                    games.push((ci, i, j));
                } else {
                    excluded.push((ci, i, j));
                }
            }
        }
    }
    let unplayed_games = excluded.len();

    // 3. Judge every game with the order-debiased engine judge, in parallel.
    let outcomes: Vec<Result<lighttrack_engine::PairwiseOutcome, lighttrack_engine::Failed>> =
        parallel_map(games.len(), jobs, |g| {
            let (ci, i, j) = games[g];
            run_pairwise_accounted(
                engine,
                jp,
                jm,
                &cases[ci].input,
                shown(rubric, cases[ci].expected.as_deref()),
                output(i, ci).unwrap_or_default(),
                output(j, ci).unwrap_or_default(),
                criteria.as_deref(),
            )
        });

    // 4. Fold outcomes (in game order — deterministic at any --jobs): accrue judge cost/tokens and
    // collect the per-game winners, then tally standings + head-to-head matrix. `parallel_map` is
    // eager, so every game has already been run and PAID FOR by the time we fold. A `?` here would
    // discard the whole matrix — every good verdict and the generation spend — on one transient
    // tail failure, and skip `post_run` so the cost never lands in the ledger. Instead, drop the
    // failed game (count it), keep the rest, and always reach `post_run`.
    let (mut judge_cost, mut judge_tokens) = (0.0_f64, 0u64);
    let mut played: Vec<(usize, usize, usize)> = Vec::with_capacity(games.len());
    let mut winners: Vec<(PairwiseWinner, bool)> = Vec::with_capacity(games.len());
    // The judge's own rationale per game. `PairwiseOutcome.reasoning` was computed (and paid for) on
    // every game and then thrown away — a ranking with no recorded "why" is an unauditable verdict.
    let mut game_log: Vec<Value> = Vec::new();
    let (mut judge_errors, mut injected, mut score_post_failures) = (0u32, 0u32, 0u32);
    // `None` until a game is actually judged — a matrix with no verdicts claims nothing.
    let mut judge_determinism: Option<Determinism> = None;
    for (&g, outcome) in games.iter().zip(outcomes) {
        match outcome {
            Ok(o) => {
                let game_cost = o.cost_usd.unwrap_or_else(|| {
                    price_gen_cost(prices, jp, jm, Some(o.input_tokens), Some(o.output_tokens))
                });
                judge_cost += game_cost;
                judge_tokens += o.tokens;
                judge_determinism =
                    Some(judge_determinism.map_or(o.determinism, |p| p.weakest(o.determinism)));
                let (ci, i, j) = g;
                if o.injection_suspected {
                    injected += 1;
                    eprintln!(
                        "  injection attempt [case {}, {} vs {}]: an answer imitated a prompt \
                         boundary (neutralized)",
                        ci + 1,
                        labels[i],
                        labels[j]
                    );
                }
                if game_log.len() < MAX_LOGGED_GAMES {
                    game_log.push(json!({
                        "case": ci + 1, "a": labels[i], "b": labels[j],
                        "winner": format!("{:?}", o.winner), "position_bias": o.position_bias,
                        "injection_suspected": o.injection_suspected,
                        "reasoning": trunc_reasoning(&o.reasoning),
                    }));
                }
                // Every game is a case result, posted run-scoped so pairwise stops being the one mode
                // whose per-case verdicts existed only inside a capped report array. The score is A's
                // outcome (win 1.0 / tie 0.5 / loss 0.0) — pairwise has no absolute scale.
                let (value, a_won) = match o.winner {
                    PairwiseWinner::A => (1.0, true),
                    PairwiseWinner::Tie => (0.5, false),
                    PairwiseWinner::B => (0.0, false),
                };
                let score = json!({
                    "project_id": bench.project_id,
                    "rubric": format!("{}:{} vs {}", bench.name, labels[i], labels[j]),
                    "kind": ScoreKind::PairwiseGame.as_str(),
                    "rubric_id": bench.rubric_id,
                    "run_id": run_id, "case_index": ci as u32 + 1,
                    "value": value, "max": 1.0, "pass": a_won,
                    "reasoning": trunc_reasoning(&o.reasoning),
                    "detail": crate::provenance::pairwise_detail(&o),
                    "scored_by": format!("{jp}/{jm}"), "cost_usd": game_cost,
                });
                // Best-effort: a transient post failure must not discard a paid-for round-robin, but
                // it is counted into the run report rather than silently dropped.
                if let Err(e) = post(cli, http, "/v1/scores", &score) {
                    eprintln!(
                        "  case {}: game score post failed (verdict not persisted): {e}",
                        ci + 1
                    );
                    score_post_failures += 1;
                }
                played.push(g);
                winners.push((o.winner, o.position_bias));
            }
            Err(e) => {
                let (ci, i, j) = g;
                // A failed game was still billed (both orders, when one of them is what failed):
                // charge it to the judge total instead of letting an erroring judge look cheap.
                let (lost, _) = crate::rubric::tally::spend_cost(&e.spend, prices, jp, jm);
                judge_cost += lost;
                judge_tokens += e.spend.tokens();
                eprintln!(
                    "  judge error [case {}, {} vs {}]: {e} (spent ${lost:.5})",
                    ci + 1,
                    labels[i],
                    labels[j]
                );
                judge_errors += 1;
                excluded.push(g);
            }
        }
    }
    let (standings, beats, bias_count) = tally(n_t, &played, &winners, &excluded);

    print_ranking(&labels, &standings);
    print_matrix(&labels, &beats);
    println!(
        "  games={}  unplayed={unplayed_games}  judge_errors={judge_errors}  positional_ties(bias)={bias_count}  injection_attempts={injected}  gen_cost=${gen_cost:.5}  judge_cost=${judge_cost:.5}  total=${:.5}",
        played.len(),
        gen_cost + judge_cost,
    );

    post_run(
        cli,
        http,
        bench,
        &run_id,
        &labels,
        &standings,
        &beats,
        played.len(),
        unplayed_games,
        judge_errors,
        bias_count,
        injected,
        score_post_failures,
        gen_determinism,
        judge_determinism,
        generation,
        &self_preference,
        game_log,
        gen_cost,
        judge_cost,
        gen_tokens + judge_tokens,
    )
}

/// Per-game rationales are stored on the run report, which is read whole — so a full round-robin
/// (quadratic in targets) is capped instead of writing an unbounded blob. `n_games` always reports
/// the true total; `games_logged` says how much of it the report kept.
const MAX_LOGGED_GAMES: usize = 200;
/// Upper bound on one stored rationale, matching the score-detail bound in `core`.
fn trunc_reasoning(s: &str) -> String {
    let n = lighttrack_core::MAX_REASONING_CHARS;
    if s.chars().count() <= n {
        return s.to_string();
    }
    s.chars().take(n - 1).chain(std::iter::once('…')).collect()
}

/// Number of games in a full round-robin: one per unordered target pair, per case. `O(n_t² · n_c)`.
fn round_robin_games(n_t: usize, n_c: usize) -> usize {
    n_c * n_t * n_t.saturating_sub(1) / 2
}

/// Roll per-game winners (aligned with `games`) into standings + a head-to-head matrix + a count of
/// games decided a tie by position bias. `excluded` are scheduled games that were never judged; they
/// are charged to both participants' `excluded` and never enter a win rate. Pure, so the aggregation
/// is unit-tested without live calls.
fn tally(
    n_t: usize,
    games: &[(usize, usize, usize)],
    winners: &[(PairwiseWinner, bool)],
    excluded: &[(usize, usize, usize)],
) -> (Vec<Standing>, Vec<Vec<u32>>, u32) {
    let mut standings = vec![Standing::default(); n_t];
    let mut beats = vec![vec![0u32; n_t]; n_t]; // beats[i][j] = times i beat j
    let mut bias_count = 0u32;
    for &(_, i, j) in excluded {
        standings[i].excluded += 1;
        standings[j].excluded += 1;
    }
    for (&(_, i, j), &(winner, bias)) in games.iter().zip(winners) {
        if bias {
            bias_count += 1;
            standings[i].positional_ties += 1;
            standings[j].positional_ties += 1;
        }
        match winner {
            PairwiseWinner::A => {
                standings[i].wins += 1;
                standings[j].losses += 1;
                beats[i][j] += 1;
            }
            PairwiseWinner::B => {
                standings[j].wins += 1;
                standings[i].losses += 1;
                beats[j][i] += 1;
            }
            PairwiseWinner::Tie => {
                standings[i].ties += 1;
                standings[j].ties += 1;
            }
        }
    }
    (standings, beats, bias_count)
}

/// Ranking by win-rate (ties = half-wins), descending, stable on original target order.
fn print_ranking(labels: &[String], standings: &[Standing]) {
    let mut order: Vec<usize> = (0..labels.len()).collect();
    order.sort_by(|&a, &b| {
        standings[b]
            .win_rate()
            .total_cmp(&standings[a].win_rate())
            .then(a.cmp(&b))
    });
    println!("  win-rate ranking:");
    for (rank, &i) in order.iter().enumerate() {
        let s = &standings[i];
        println!(
            "    {}. {:<20} win_rate={:.3}  W-L-T={}-{}-{}  positional_ties={}  excluded={}",
            rank + 1,
            trunc(&labels[i], 20),
            s.win_rate(),
            s.wins,
            s.losses,
            s.ties,
            s.positional_ties,
            s.excluded
        );
    }
}

/// Head-to-head matrix: cell (row, col) = times the row target beat the column target.
fn print_matrix(labels: &[String], beats: &[Vec<u32>]) {
    let n = labels.len();
    println!("  head-to-head (row beats col):");
    print!("    {:<14}", "");
    for j in 0..n {
        print!("{:>5}", format!("T{}", j + 1));
    }
    println!();
    for (i, row) in beats.iter().enumerate() {
        print!("    T{:<2} {:<10}", i + 1, trunc(&labels[i], 10));
        for (j, wins) in row.iter().enumerate() {
            if i == j {
                print!("{:>5}", "-");
            } else {
                print!("{:>5}", wins);
            }
        }
        println!();
    }
}

fn trunc(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    } else {
        s.to_string()
    }
}

/// Record the pairwise phase as a benchmark run (mode `pairwise`) so its cost lands in run totals.
#[allow(clippy::too_many_arguments)]
fn post_run(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    bench: &Benchmark,
    run_id: &str,
    labels: &[String],
    standings: &[Standing],
    beats: &[Vec<u32>],
    n_games: usize,
    unplayed_games: usize,
    judge_errors: u32,
    bias_count: u32,
    injected: u32,
    score_post_failures: u32,
    gen_determinism: Option<Determinism>,
    judge_determinism: Option<Determinism>,
    generation: Vec<Value>,
    self_preference: &[String],
    game_log: Vec<Value>,
    gen_cost: f64,
    judge_cost: f64,
    total_tokens: u64,
) -> Result<()> {
    let ranking: Vec<Value> = labels
        .iter()
        .enumerate()
        .map(|(i, l)| {
            json!({
                "target": l, "win_rate": standings[i].win_rate(),
                "wins": standings[i].wins, "losses": standings[i].losses, "ties": standings[i].ties,
                "positional_ties": standings[i].positional_ties, "excluded": standings[i].excluded,
            })
        })
        .collect();
    let mut report = json!({
        "mode": "pairwise", "targets": labels, "ranking": ranking,
        "beats_matrix": beats, "n_games": n_games, "unplayed_games": unplayed_games,
        "judge_errors": judge_errors,
        "positional_bias_ties": bias_count, "injection_suspected_games": injected,
        "self_preference_targets": self_preference,
        // `games` is a bounded preview of `n_games`; `games_truncated` says so outright, so a reader
        // can never mistake the clipped list for the full round-robin. Every game — logged or not —
        // is a run-scoped case result in `scores` (`GET /v1/scores?run=<id>`).
        "games_logged": game_log.len(), "games_truncated": game_log.len() < n_games,
        "games": game_log,
        "score_post_failures": score_post_failures,
        "gen_cost_usd": gen_cost, "judge_cost_usd": judge_cost,
        // Per target: retries the generation spent and the weakest schema guarantee it kept.
        "generation": generation,
    });
    stamp_determinism(&mut report, gen_determinism, judge_determinism);
    // A pairwise run ranks targets against each other — there is no baseline to regress against, so
    // its honest status in the unified vocabulary is `no_baseline` (never gates a build).
    let run = json!({
        "id": run_id,
        "benchmark_id": bench.id, "n_cases": n_games as u32, "cost_usd": gen_cost + judge_cost,
        "status": "no_baseline", "finished_at": crate::util::now_ts(),
        "total_tokens": total_tokens, "report": report,
    });
    post(cli, http, "/v1/benchmark-runs", &run)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn a_rubric_that_hides_the_expected_answer_hides_it_from_the_pairwise_judge_too() {
        let mut r: Rubric =
            serde_json::from_value(serde_json::json!({ "name": "r", "dimensions": [] }))
                .expect("rubric");
        assert_eq!(shown(&None, Some("bug")), Some("bug"));
        assert_eq!(shown(&Some(r.clone()), Some("bug")), Some("bug"));
        r.hide_expected = true;
        assert_eq!(shown(&Some(r), Some("bug")), None);
    }

    #[test]
    fn tally_builds_matrix_and_standings() {
        // 3 targets, one case → 3 games: (0,1), (0,2), (1,2).
        let games = vec![(0, 0, 1), (0, 0, 2), (0, 1, 2)];
        // 0 beats 1 (A); 2 beats 0 (B); 1 ties 2. Middle game is a position-bias tie.
        let winners = vec![
            (PairwiseWinner::A, false),
            (PairwiseWinner::B, true),
            (PairwiseWinner::Tie, false),
        ];
        let (standings, beats, bias) = tally(3, &games, &winners, &[]);
        assert_eq!(bias, 1, "one game was a positional tie");
        // Target 0: beat 1, lost to 2 → 1W-1L-0T.
        assert_eq!(
            (standings[0].wins, standings[0].losses, standings[0].ties),
            (1, 1, 0)
        );
        // Target 1: lost to 0, tied 2 → 0W-1L-1T.
        assert_eq!(
            (standings[1].wins, standings[1].losses, standings[1].ties),
            (0, 1, 1)
        );
        // Target 2: beat 0, tied 1 → 1W-0L-1T.
        assert_eq!(
            (standings[2].wins, standings[2].losses, standings[2].ties),
            (1, 0, 1)
        );
        // Head-to-head: 0 beat 1 once; 2 beat 0 once.
        assert_eq!(beats[0][1], 1);
        assert_eq!(beats[2][0], 1);
        assert_eq!(beats[1][0], 0);
    }

    #[test]
    fn round_robin_games_is_quadratic_in_targets() {
        // 2 targets × N cases = N games (the common "A vs B" shape).
        assert_eq!(round_robin_games(2, 100), 100);
        // The report's danger case: 8 targets × 100 cases = 2800 games ⇒ 5600 judge calls.
        assert_eq!(round_robin_games(8, 100), 2800);
        // 4→8 targets is a ~4.7× jump for a 2× target list (600 → 2800 games at 100 cases).
        assert_eq!(round_robin_games(4, 100), 600);
        // Degenerate inputs don't panic (saturating_sub guards n_t = 0).
        assert_eq!(round_robin_games(0, 100), 0);
        assert_eq!(round_robin_games(1, 100), 0);
    }

    #[test]
    fn win_rate_counts_ties_as_half() {
        let s = Standing {
            wins: 2,
            losses: 1,
            ties: 1,
            ..Default::default()
        };
        // (2 + 0.5) / 4 = 0.625
        assert!(approx(s.win_rate(), 0.625));
        // No games → neutral 0.5.
        assert!(approx(Standing::default().win_rate(), 0.5));
    }

    #[test]
    fn ranking_order_is_by_win_rate_desc_stable() {
        // Two targets tied on win-rate keep their original index order.
        let standings = [
            Standing {
                wins: 1,
                losses: 1,
                ties: 0,
                ..Default::default()
            }, // 0.5
            Standing {
                wins: 2,
                losses: 0,
                ties: 0,
                ..Default::default()
            }, // 1.0
            Standing {
                wins: 1,
                losses: 1,
                ties: 0,
                ..Default::default()
            }, // 0.5
        ];
        let mut order: Vec<usize> = (0..3).collect();
        order.sort_by(|&a, &b| {
            standings[b]
                .win_rate()
                .total_cmp(&standings[a].win_rate())
                .then(a.cmp(&b))
        });
        assert_eq!(
            order,
            vec![1, 0, 2],
            "highest win-rate first, ties keep index order"
        );
    }

    /// The case the per-target split exists for: a target whose candidates failed on most cases is
    /// ranked on the games it did play, and its win rate renders like one earned over every case.
    /// The split must disclose that without moving any win rate or the ranking order.
    #[test]
    fn excluded_and_positional_ties_are_counted_per_target_beside_an_unchanged_win_rate() {
        // 3 targets x 4 cases = 12 scheduled games. Target 2 generated only on case 3.
        let games = vec![
            (0, 0, 1),
            (1, 0, 1),
            (2, 0, 1),
            (3, 0, 1),
            (3, 0, 2),
            (3, 1, 2),
        ];
        let winners = vec![
            (PairwiseWinner::A, false),   // 0 beats 1
            (PairwiseWinner::Tie, true),  // orders disagreed
            (PairwiseWinner::Tie, false), // agreed tie
            (PairwiseWinner::Tie, true),  // orders disagreed
            (PairwiseWinner::B, false),   // 2 beats 0
            (PairwiseWinner::B, false),   // 2 beats 1
        ];
        let excluded = vec![
            (0, 0, 2),
            (0, 1, 2),
            (1, 0, 2),
            (1, 1, 2),
            (2, 0, 2),
            (2, 1, 2),
        ];
        assert_eq!(games.len() + excluded.len(), round_robin_games(3, 4));
        let (s, _beats, bias) = tally(3, &games, &winners, &excluded);
        assert_eq!(bias, 2);
        // Floor: the win rates and W-L-T the ranking printed before the split, unchanged.
        let wr: Vec<f64> = s.iter().map(Standing::win_rate).collect();
        assert!(
            approx(wr[0], 0.5) && approx(wr[1], 0.3) && approx(wr[2], 1.0),
            "{wr:?}"
        );
        assert_eq!((s[2].wins, s[2].losses, s[2].ties), (2, 0, 0));
        // Target: the per-target disclosure.
        assert_eq!((s[0].excluded, s[1].excluded, s[2].excluded), (3, 3, 6));
        assert_eq!(
            (
                s[0].positional_ties,
                s[1].positional_ties,
                s[2].positional_ties
            ),
            (2, 2, 0)
        );
        // Target 2 tops the ranking on 2 of its 8 scheduled games; the split is what says so.
        assert_eq!(s[2].games() + s[2].excluded, 8);
    }
}
