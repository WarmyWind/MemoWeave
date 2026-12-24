//! Line-delimited bridge to the production reranker for offline public benchmarks.
use chrono::NaiveDate;
use memoweave_domain::calendar::{
    evidence::{TimeBasis, bind_time, elapsed_days},
    mentions::{DayWindow, calendar_mentions},
};
use memoweave_retrieval::recall_rank::{
    Passage, cover_facets, interleave_facets, largely_overlapping_spans, rank_passages,
    rank_temporal_passages, span_covers,
};
use memoweave_retrieval::temporal::TemporalQuery;
use serde::Deserialize;
use std::io::{self, BufRead, Write};

#[derive(Deserialize)]
struct Candidate {
    text: String,
    group: String,
    prior: f64,
    source_day: Option<NaiveDate>,
}

#[derive(Deserialize)]
struct CalendarInput {
    text: String,
    source_day: Option<NaiveDate>,
}

#[derive(Deserialize)]
struct Region {
    group: usize,
    start: u32,
    end: u32,
}

#[derive(Deserialize)]
struct TimeInput {
    excerpt: String,
    quote: String,
    expression: String,
    basis: TimeBasis,
    source_day: Option<NaiveDate>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Request {
    Rank {
        question: String,
        candidates: Vec<Candidate>,
        #[serde(default)]
        temporal: bool,
    },
    Interleave {
        lists: Vec<Vec<usize>>,
        direct_hits: usize,
        limit: usize,
    },
    Cover {
        coverage_lists: Vec<Vec<usize>>,
        regions: Vec<Region>,
        direct_hits: usize,
        limit: usize,
        #[serde(default)]
        require_containment: bool,
    },
    Calendar {
        calendar: Vec<CalendarInput>,
    },
    BindTime {
        bind_time: Vec<TimeInput>,
    },
    Elapsed {
        elapsed: [DayWindow; 2],
    },
    TimeQuery {
        time_query: CalendarInput,
    },
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut output = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let request: Request = serde_json::from_str(&line?)?;
        let response = match request {
            Request::Rank {
                question,
                candidates,
                temporal,
            } => {
                let passages = candidates
                    .iter()
                    .map(|candidate| Passage {
                        text: &candidate.text,
                        group: &candidate.group,
                        prior: candidate.prior,
                        explicit: false,
                    })
                    .collect::<Vec<_>>();
                let order = if temporal {
                    let times = candidates
                        .iter()
                        .map(|candidate| candidate.source_day)
                        .collect::<Vec<_>>();
                    rank_temporal_passages(&question, &passages, None, &times)
                } else {
                    rank_passages(&question, &passages)
                };
                serde_json::to_value(order)?
            }
            Request::Interleave {
                lists,
                direct_hits,
                limit,
            } => serde_json::to_value(
                interleave_facets(&lists, direct_hits, limit)
                    .into_iter()
                    .map(|(pass, index)| lists[pass][index])
                    .collect::<Vec<_>>(),
            )?,
            Request::Cover {
                coverage_lists,
                regions,
                direct_hits,
                limit,
                require_containment,
            } => {
                if coverage_lists
                    .iter()
                    .flatten()
                    .any(|&item| item >= regions.len())
                {
                    return Err("evidence coordinates missing for ranked candidate".into());
                }
                let spans_cover = if require_containment {
                    span_covers
                } else {
                    largely_overlapping_spans
                };
                let covers = |&left: &usize, &right: &usize| {
                    let (a, b) = (&regions[left], &regions[right]);
                    a.group == b.group && spans_cover((a.start, a.end), (b.start, b.end))
                };
                serde_json::to_value(
                    cover_facets(&coverage_lists, direct_hits, limit, covers)
                        .into_iter()
                        .map(|(p, i)| coverage_lists[p][i])
                        .collect::<Vec<_>>(),
                )?
            }
            Request::Calendar { calendar } => serde_json::to_value(
                calendar
                    .into_iter()
                    .map(|input| calendar_mentions(&input.text, input.source_day))
                    .collect::<Vec<_>>(),
            )?,
            Request::BindTime { bind_time: inputs } => serde_json::to_value(
                inputs
                    .into_iter()
                    .map(|input| {
                        bind_time(
                            &input.excerpt,
                            &input.quote,
                            &input.expression,
                            input.basis,
                            input.source_day,
                        )
                    })
                    .collect::<Vec<_>>(),
            )?,
            Request::Elapsed {
                elapsed: [start, end],
            } => serde_json::to_value(elapsed_days(start, end))?,
            Request::TimeQuery { time_query } => {
                let plan = TemporalQuery::new(&time_query.text, time_query.source_day);
                serde_json::json!({"plan": plan, "lookup_windows": plan.lookup_windows().collect::<Vec<_>>()})
            }
        };
        serde_json::to_writer(&mut output, &response)?;
        writeln!(output)?;
        output.flush()?;
    }
    Ok(())
}
