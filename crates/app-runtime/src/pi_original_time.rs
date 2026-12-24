//! Literal calendar readings for excerpts delivered within the current question.
use super::*;
use memoweave_domain::calendar::{
    evidence::{BoundTime, TimeBasis, bind_time, elapsed_days},
    mentions::DayWindow,
};
use memoweave_ingestion::EvidenceResolver;
use serde::Serialize;
use serde_json::Value;

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum State {
    Occurred,
    Planned,
    Negated,
    Corrected,
    Uncertain,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    evidence_id: String,
    actor: String,
    event: String,
    state: State,
    quote: String,
    expression: String,
    basis: TimeBasis,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    claims: Vec<Claim>,
    #[serde(default)]
    elapsed: bool,
}

fn request(value: &Value) -> Result<Request, ToolError> {
    let request: Request = serde_json::from_value(value.clone()).map_err(|_| ToolError::Invalid)?;
    if request.claims.is_empty()
        || request.claims.len() > 4
        || request.elapsed && request.claims.len() != 2
        || request.claims.iter().any(|c| {
            c.evidence_id.len() != 73
                || c.actor.chars().count() > 120
                || c.event.trim().is_empty()
                || c.event.chars().count() > 240
                || c.quote.trim().is_empty()
                || c.quote.chars().count() > 600
                || c.expression.chars().count() > 200
        })
    {
        return Err(ToolError::Invalid);
    }
    Ok(request)
}

fn zone(time: &OccurrenceTime) -> Option<&str> {
    match time {
        OccurrenceTime::Known { at } => Some(&at.original_timezone),
        OccurrenceTime::Interval { range }
            if range.start.original_timezone == range.end.original_timezone =>
        {
            Some(&range.start.original_timezone)
        }
        _ => None,
    }
}

impl PiOriginals {
    pub(crate) fn time_tool(self: &Arc<Self>) -> ToolRegistration {
        let authorize = self.clone();
        let owner = self.clone();
        ToolRegistration {
            name: "resolve_memory_time".into(),
            description: "Resolve time for an event in a literal excerpt already returned by memory_search or read_memory_source. Copy the evidence_id, actor, event and a single contiguous supporting quote. Use literal with exactly the date phrase contained in the quote, source_day for a direct same-day report, reported_by for evidence that only bounds an earlier event, or unresolved. Leave expression empty for the last three bases. Mark occurred, planned, negated, corrected or uncertain. For elapsed calendar days pass exactly two supported endpoints of the same period in start-to-end order and set elapsed=true.".into(),
            parameters: ParameterKind::Structured {
                schema: json!({"type":"object", "properties":{
                    "elapsed":{"type":"boolean"},
                    "claims":{"type":"array","minItems":1,"maxItems":4,"items":{
                        "type":"object","properties":{
                            "evidence_id":{"type":"string","maxLength":73},
                            "actor":{"type":"string","maxLength":120},
                            "event":{"type":"string","minLength":1,"maxLength":240},
                            "state":{"enum":["occurred","planned","negated","corrected","uncertain"]},
                            "quote":{"type":"string","minLength":1,"maxLength":600},
                            "expression":{"type":"string","maxLength":200},
                            "basis":{"enum":["literal","source_day","reported_by","unresolved"]}
                        },"required":["evidence_id","actor","event","state","quote","expression","basis"],
                        "additionalProperties":false
                    }}
                },"required":["claims"],"additionalProperties":false}),
                validate: Arc::new(|value| request(value).is_ok()),
            },
            impact: ToolImpact::Read,
            resource: memory_resource(),
            authorize: Arc::new(move |args, epochs, _| {
                authorize.profile.policy().cache_stamp().is_ok_and(|p| p.epochs == *epochs)
                    && request(args).and_then(|args| authorize.time_references(&args)).is_ok_and(|(_, refs)| {
                        refs.iter().all(|(reference, _)| authorize.current(&reference.source, &reference.source_revision).is_ok())
                    })
            }),
            execute: Arc::new(move |args, live| owner.resolve_time(request(args)?, live)),
        }
    }

    fn time_references(
        &self,
        request: &Request,
    ) -> Result<(u64, Vec<(EvidenceRef, String)>), ToolError> {
        let state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        let references = request
            .claims
            .iter()
            .map(|claim| {
                state
                    .time_excerpts
                    .get(&claim.evidence_id)
                    .cloned()
                    .ok_or(ToolError::Denied)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((state.generation, references))
    }

    fn resolve_time(&self, request: Request, live: &dyn Fn() -> bool) -> Result<Value, ToolError> {
        if !live() {
            return Err(ToolError::Denied);
        }
        let (generation, references) = self.time_references(&request)?;
        let mut results = Vec::with_capacity(references.len());
        let mut windows = Vec::with_capacity(references.len());
        for (claim, (reference, citation)) in request.claims.iter().zip(&references) {
            self.current(&reference.source, &reference.source_revision)?;
            let source = self
                .sources
                .resolve(reference, &UseScope::LongTerm)
                .map_err(|_| ToolError::Stale)?;
            if source.current_revision != reference.source_revision
                || !source
                    .exact_text
                    .as_deref()
                    .is_some_and(|text| text.starts_with(citation))
            {
                return Err(ToolError::Stale);
            }
            let occurrence = &source.time.occurred;
            let binding = bind_time(
                citation,
                &claim.quote,
                &claim.expression,
                claim.basis,
                occurrence_day(occurrence),
            )
            .ok_or(ToolError::Invalid)?;
            windows.push((
                endpoint(claim, &binding),
                zone(occurrence).map(str::to_owned),
            ));
            results.push(
                json!({"actor":claim.actor,"event":claim.event,"state":claim.state,
                "evidence_id":claim.evidence_id,"reference":reference,"quote":claim.quote,
                "expression":claim.expression,"time":binding}),
            );
        }
        let elapsed = match windows.as_slice() {
            [(Some(start), first), (Some(end), last)]
                if request.elapsed
                    && (references[0].0.source == references[1].0.source
                        || first.is_some() && first == last) =>
            {
                elapsed_days(*start, *end)
            }
            _ => None,
        };
        if !live() || self.generation()? != generation {
            return Err(ToolError::Stale);
        }
        for (reference, _) in &references {
            self.current(&reference.source, &reference.source_revision)?;
        }
        Ok(json!({"claims":results,"elapsed_civil_days":elapsed,
            "note":"These are interpretations of the quoted claims. Source day is when the statement was recorded. A reported_by day bounds an earlier event. Verify that the actor, event and state match the question before using a date."}))
    }
}

fn endpoint(claim: &Claim, binding: &BoundTime) -> Option<DayWindow> {
    if !matches!(claim.state, State::Occurred | State::Corrected) {
        return None;
    }
    binding.window.or_else(|| {
        if binding.basis == TimeBasis::SourceDay {
            binding.source_day.map(DayWindow::day)
        } else {
            None
        }
    })
}
