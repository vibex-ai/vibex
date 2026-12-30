use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{
    Datelike, Duration, FixedOffset, Local, LocalResult, NaiveDate, NaiveDateTime, TimeZone,
    Timelike,
};
use vibex_agent::AgentUsageTelemetryEvent;
use vibex_core::{
    AgentSessionTurnTokenUsage, AgentTokenUsage, AgentTurnUsageFact, AgentUsageAggregate,
    AgentUsageAnnualDay, AgentUsageAnnualProjection, AgentUsageBreakdowns, AgentUsageCacheHitRate,
    AgentUsageCounterOrigin, AgentUsageCoverage, AgentUsageCoverageSummary,
    AgentUsageDailyModelUsage, AgentUsageDimension, AgentUsageDimensionRow,
    AgentUsageEffectiveRange, AgentUsageFilterOption, AgentUsageFilterOptions,
    AgentUsageMetricCoverage, AgentUsageMetricValue, AgentUsageRange, AgentUsageRankedEntry,
    AgentUsageSortDirection, AgentUsageSortMetric, AgentUsageStatistics,
    AgentUsageStatisticsRequest, AgentUsageTimeZone, AgentUsageTrendBucket,
    AgentUsageWeekdayHourCell, RuntimeBindingId, TimelineItemId, VibexError, VibexResult,
    VibexSessionId, agent_usage_reporting_contract,
    uncached_input_tokens_without_cache_double_count, unix_timestamp_ms,
};
use vibex_db::{
    AgentSessionRuntimeRepository, AgentUsageFactProjection, AgentUsageRepository,
    MAX_AGENT_USAGE_QUERY_ROWS, RuntimeBindingRepository, apply_migrations, database_is_current,
    open_database,
};

type TokenUsageCacheMap = BTreeMap<(String, String), Option<AgentTokenUsage>>;
type SessionTurnUsageCacheMap = BTreeMap<String, Vec<AgentSessionTurnTokenUsage>>;

const MAX_SESSION_TURN_USAGE_ROWS: usize = 2_000;

/// Opens the usage database, migrating it only when the recorded schema version
/// is behind this build so hot read/write queries never trigger redundant schema
/// checks or compatibility backfill writes.
fn open_migrated_database(path: &Path) -> VibexResult<rusqlite::Connection> {
    let mut connection = open_database(path)?;
    if !database_is_current(&connection)? {
        apply_migrations(&mut connection)?;
    }
    Ok(connection)
}

#[derive(Clone)]
pub struct AgentUsageService {
    db_path: PathBuf,
    token_usage_cache: Arc<Mutex<TokenUsageCacheMap>>,
    session_turn_usage_cache: Arc<Mutex<SessionTurnUsageCacheMap>>,
}

impl AgentUsageService {
    pub fn new(db_path: impl Into<PathBuf>) -> VibexResult<Self> {
        let db_path = db_path.into();
        let _connection = open_migrated_database(&db_path)?;
        Ok(Self {
            db_path,
            token_usage_cache: Arc::new(Mutex::new(BTreeMap::new())),
            session_turn_usage_cache: Arc::new(Mutex::new(BTreeMap::new())),
        })
    }

    pub fn database_path(&self) -> &Path {
        &self.db_path
    }

    pub fn apply_telemetry_event(&self, event: AgentUsageTelemetryEvent) -> VibexResult<bool> {
        let mut connection = open_migrated_database(&self.db_path)?;
        match event {
            AgentUsageTelemetryEvent::ExecutionDispatched {
                execution,
                counter_origin,
            } => {
                if counter_origin == AgentUsageCounterOrigin::KnownZero
                    && let Err(error) = RuntimeBindingRepository::claim_usage_zero_baseline(
                        &connection,
                        &execution.stream.binding_id,
                        execution.stream.activation_generation,
                        &execution.usage_execution_id,
                    )
                {
                    tracing::warn!(
                        target: "vibex_desktop",
                        error_code = %error.code,
                        "Agent usage zero-baseline claim failed after prompt dispatch"
                    );
                }
                let session_key = execution.stream.session_id.as_str().to_string();
                let changed = AgentUsageRepository::record_execution(&connection, &execution)?;
                if changed {
                    self.session_turn_usage_cache
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .remove(&session_key);
                }
                Ok(changed)
            }
            AgentUsageTelemetryEvent::Observation(observation) => {
                let session_key = observation.stream.session_id.as_str().to_string();
                let cache_key = (
                    session_key.clone(),
                    observation.stream.binding_id.as_str().to_string(),
                );
                let changed =
                    AgentUsageRepository::apply_observation(&mut connection, &observation)?
                        .changed();
                if changed {
                    self.token_usage_cache
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .remove(&cache_key);
                    self.session_turn_usage_cache
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .remove(&session_key);
                }
                Ok(changed)
            }
            AgentUsageTelemetryEvent::ExecutionStatus(update) => {
                let session_key = update.execution.stream.session_id.as_str().to_string();
                let changed = AgentUsageRepository::record_execution_status(&connection, &update)?;
                if changed {
                    self.session_turn_usage_cache
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .remove(&session_key);
                }
                Ok(changed)
            }
        }
    }

    pub fn latest_token_usage(
        &self,
        session_id: &VibexSessionId,
        binding_id: Option<&RuntimeBindingId>,
    ) -> VibexResult<Option<AgentTokenUsage>> {
        let mut connection = None;
        let binding_id = match binding_id {
            Some(binding_id) => Some(binding_id.clone()),
            None => {
                let opened = open_migrated_database(&self.db_path)?;
                let binding_id =
                    AgentSessionRuntimeRepository::get_runtime_state(&opened, session_id)?
                        .and_then(|state| state.current_binding_id);
                connection = Some(opened);
                binding_id
            }
        };
        let Some(binding_id) = binding_id else {
            return Ok(None);
        };
        let cache_key = (
            session_id.as_str().to_string(),
            binding_id.as_str().to_string(),
        );
        {
            let cache = self
                .token_usage_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(usage) = cache.get(&cache_key) {
                return Ok(usage.clone());
            }
        }
        let connection = match connection {
            Some(connection) => connection,
            None => open_migrated_database(&self.db_path)?,
        };
        let usage = AgentUsageRepository::latest_observed_fact_for_binding(
            &connection,
            session_id,
            &binding_id,
        )
        .map(|fact| fact.map(token_usage_from_fact))?;
        self.token_usage_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(cache_key, usage.clone());
        Ok(usage)
    }

    pub fn session_turn_token_usage(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<Vec<AgentSessionTurnTokenUsage>> {
        let cache_key = session_id.as_str().to_string();
        {
            let cache = self
                .session_turn_usage_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(turns) = cache.get(&cache_key) {
                return Ok(turns.clone());
            }
        }
        let connection = open_migrated_database(&self.db_path)?;
        let facts = AgentUsageRepository::list_session_turn_facts(
            &connection,
            session_id,
            MAX_SESSION_TURN_USAGE_ROWS,
        )?;
        let turns: Vec<AgentSessionTurnTokenUsage> = facts
            .into_iter()
            .map(|(fact, user_timeline_item_id)| {
                session_turn_token_usage_from_fact(fact, user_timeline_item_id)
            })
            .collect();
        self.session_turn_usage_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(cache_key, turns.clone());
        Ok(turns)
    }

    pub fn query_statistics(
        &self,
        request: AgentUsageStatisticsRequest,
    ) -> VibexResult<AgentUsageStatistics> {
        self.query_statistics_at(request, unix_timestamp_ms())
    }

    fn query_statistics_at(
        &self,
        request: AgentUsageStatisticsRequest,
        generated_at_ms: i64,
    ) -> VibexResult<AgentUsageStatistics> {
        validate_request(&request)?;
        let time_zone = ResolvedUsageTimeZone::resolve(&request.time_zone)?;
        let bounds = query_bounds(&request, &time_zone, generated_at_ms)?;
        let annual_buckets = build_annual_time_buckets(&time_zone, generated_at_ms)?;
        let annual_start_at_ms = annual_buckets
            .first()
            .map(|bucket| bucket.start_at_ms)
            .unwrap_or(bounds.start_at_ms);
        let annual_end_at_ms = generated_at_ms.saturating_add(1);
        let connection = open_migrated_database(&self.db_path)?;
        let all_facts = AgentUsageRepository::list_facts_in_range(
            &connection,
            bounds.start_at_ms.min(annual_start_at_ms),
            bounds.end_at_ms.max(annual_end_at_ms),
            MAX_AGENT_USAGE_QUERY_ROWS.saturating_add(1),
        )?;
        if all_facts.len() > MAX_AGENT_USAGE_QUERY_ROWS {
            return Err(VibexError::validation(
                "agent_usage_query_too_large",
                "Agent usage query exceeded the supported row limit",
            ));
        }
        let filter_options = build_filter_options(&all_facts);
        let facts = all_facts
            .iter()
            .filter(|projection| fact_is_in_bounds(projection, &bounds))
            .filter(|projection| matches_filters(projection, &request))
            .collect::<Vec<_>>();
        let annual_facts = all_facts
            .iter()
            .filter(|projection| {
                projection.fact.dispatched_at_ms >= annual_start_at_ms
                    && projection.fact.dispatched_at_ms < annual_end_at_ms
            })
            .filter(|projection| matches_filters(projection, &request))
            .collect::<Vec<_>>();
        let buckets = build_time_buckets(&request, &time_zone, generated_at_ms, facts.as_slice())?;
        // `all_facts` is ordered by `dispatched_at_ms ASC`, so `facts` preserves
        // that order and each bucket's facts form a contiguous slice.
        let trend_buckets = buckets
            .iter()
            .map(|bucket| {
                let start_idx = facts.partition_point(|projection| {
                    projection.fact.dispatched_at_ms < bucket.start_at_ms
                });
                let end_idx = facts.partition_point(|projection| {
                    projection.fact.dispatched_at_ms < bucket.end_at_ms
                });
                let bucket_facts = if start_idx <= end_idx {
                    &facts[start_idx..end_idx]
                } else {
                    &[]
                };
                Ok(AgentUsageTrendBucket {
                    id: bucket.start_at_ms.to_string(),
                    label: bucket.label.clone(),
                    start_at_ms: bucket.start_at_ms,
                    end_at_ms: bucket.end_at_ms,
                    aggregate: aggregate(bucket_facts)?,
                })
            })
            .collect::<VibexResult<Vec<_>>>()?;
        let mut dimension_rows = build_dimension_rows(
            request.dimension,
            facts.as_slice(),
            trend_buckets.as_slice(),
        )?;
        sort_dimension_rows(
            dimension_rows.as_mut_slice(),
            request.sort_metric,
            request.sort_direction,
        );
        let annual =
            build_annual_projection(annual_buckets, annual_facts.as_slice(), annual_end_at_ms)?;
        let breakdowns = build_breakdowns(facts.as_slice(), &time_zone)?;

        Ok(AgentUsageStatistics {
            generated_at_ms,
            effective_range: AgentUsageEffectiveRange {
                start_at_ms: bounds.start_at_ms,
                end_at_ms: bounds.end_at_ms,
                bucket_kind: bounds.bucket_kind.to_string(),
            },
            totals: aggregate(facts.as_slice())?,
            trend_buckets,
            dimension_rows,
            filter_options,
            annual: Some(annual),
            breakdowns: Some(breakdowns),
        })
    }
}

fn token_usage_from_fact(fact: AgentTurnUsageFact) -> AgentTokenUsage {
    let input_tokens = fact.cumulative_after.input_tokens.map(|input| {
        if agent_usage_reporting_contract(&fact.agent_id).input_tokens_include_cached_read {
            uncached_input_tokens_without_cache_double_count(
                input,
                fact.cumulative_after.cached_read_tokens.unwrap_or(0),
                fact.cumulative_after.cached_write_tokens.unwrap_or(0),
                fact.cumulative_after.output_tokens.unwrap_or(0),
                fact.cumulative_after.total_tokens,
            )
        } else {
            input
        }
    });
    AgentTokenUsage {
        input_tokens,
        output_tokens: fact.cumulative_after.output_tokens,
        thought_tokens: fact.cumulative_after.thought_tokens,
        cached_read_tokens: fact.cumulative_after.cached_read_tokens,
        cached_write_tokens: fact.cumulative_after.cached_write_tokens,
        total_tokens: fact.cumulative_after.total_tokens,
        context_window_used_tokens: fact.context_window_used_tokens,
        context_window_size_tokens: fact.context_window_size_tokens,
        active_turn: None,
    }
}

fn session_turn_token_usage_from_fact(
    fact: AgentTurnUsageFact,
    user_message_timeline_item_id: Option<TimelineItemId>,
) -> AgentSessionTurnTokenUsage {
    let input_tokens = effective_uncached_input_tokens(&fact);
    AgentSessionTurnTokenUsage {
        usage_execution_id: fact.usage_execution_id,
        message_submission_id: fact.message_submission_id,
        user_message_timeline_item_id,
        agent_id: fact.agent_id,
        model_id: fact.model_id,
        execution_status: fact.execution_status,
        counter_scope: fact.counter_scope,
        api_requests: fact.api_requests,
        input_tokens,
        output_tokens: fact.delta.output_tokens,
        thought_tokens: fact.delta.thought_tokens,
        cached_read_tokens: fact.delta.cached_read_tokens,
        cached_write_tokens: fact.delta.cached_write_tokens,
        total_tokens: fact.delta.total_tokens,
        context_window_used_tokens: fact.context_window_used_tokens,
        context_window_size_tokens: fact.context_window_size_tokens,
        dispatched_at_ms: fact.dispatched_at_ms,
        completed_at_ms: fact.completed_at_ms,
    }
}

/// Resolves a fact's uncached input tokens, normalizing historical rows from
/// inclusive-input adapters (such as Codex v0.2.0 rows where `input_tokens`
/// included `cached_read_tokens`) while keeping exclusive adapters untouched.
fn effective_uncached_input_tokens(fact: &AgentTurnUsageFact) -> Option<u64> {
    let input = fact.delta.input_tokens?;
    if !agent_usage_reporting_contract(&fact.agent_id).input_tokens_include_cached_read {
        return Some(input);
    }
    let cache_read = fact.delta.cached_read_tokens.unwrap_or(0);
    let cache_write = fact.delta.cached_write_tokens.unwrap_or(0);
    let output = fact.delta.output_tokens.unwrap_or(0);
    // For Request-scoped adapters (Codex) with multiple API requests in one
    // turn, `fact.delta.total_tokens` is the sum across all requests while
    // `fact.delta.{input,output,cached_read}` describe only the final request,
    // whose matching total lives on `fact.cumulative_after`.
    let breakdown_total = if !fact.counter_scope.is_cumulative() && fact.api_requests.is_some() {
        fact.cumulative_after
            .total_tokens
            .or(fact.delta.total_tokens)
    } else {
        fact.delta.total_tokens
    };
    Some(uncached_input_tokens_without_cache_double_count(
        input,
        cache_read,
        cache_write,
        output,
        breakdown_total,
    ))
}

const MAX_CUSTOM_USAGE_RANGE_DAYS: i64 = 3_660;
const MAX_CUSTOM_DAILY_BUCKET_DAYS: i64 = 93;

fn parse_custom_date_range(
    request: &AgentUsageStatisticsRequest,
) -> VibexResult<Option<(NaiveDate, NaiveDate)>> {
    if request.range != AgentUsageRange::Custom {
        return Ok(None);
    }
    let parse_date = |value: Option<&str>| -> VibexResult<NaiveDate> {
        let raw = value
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_usage_custom_range_invalid",
                    "Custom usage range requires both start and end dates in YYYY-MM-DD format",
                )
            })?;
        NaiveDate::parse_from_str(raw, "%Y-%m-%d").map_err(|_| {
            VibexError::validation(
                "agent_usage_custom_range_invalid",
                "Custom usage range dates must be valid YYYY-MM-DD calendar dates",
            )
        })
    };
    let start = parse_date(request.custom_start_date.as_deref())?;
    let end = parse_date(request.custom_end_date.as_deref())?;
    let span_days = end.signed_duration_since(start).num_days();
    if !(0..=MAX_CUSTOM_USAGE_RANGE_DAYS).contains(&span_days) {
        return Err(VibexError::validation(
            "agent_usage_custom_range_invalid",
            "Custom usage range start date must not be after end date and must stay within 10 years",
        ));
    }
    Ok(Some((start, end)))
}

fn validate_request(request: &AgentUsageStatisticsRequest) -> VibexResult<()> {
    if !request.time_zone.validate() {
        return Err(VibexError::validation(
            "agent_usage_time_zone_invalid",
            "Agent usage time zone offset is invalid",
        ));
    }
    parse_custom_date_range(request)?;
    if request.model_ids.iter().any(|model| {
        model.trim().is_empty() || model.len() > 512 || model.chars().any(char::is_control)
    }) {
        return Err(VibexError::validation(
            "agent_usage_model_filter_invalid",
            "Agent usage model filters must be non-empty and bounded",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum ResolvedUsageTimeZone {
    System,
    Fixed(FixedOffset),
}

impl ResolvedUsageTimeZone {
    fn resolve(value: &AgentUsageTimeZone) -> VibexResult<Self> {
        match value {
            AgentUsageTimeZone::System => Ok(Self::System),
            AgentUsageTimeZone::FixedOffset { offset_minutes } => {
                FixedOffset::east_opt(offset_minutes.checked_mul(60).ok_or_else(|| {
                    VibexError::validation(
                        "agent_usage_time_zone_invalid",
                        "Agent usage time zone offset is invalid",
                    )
                })?)
                .map(Self::Fixed)
                .ok_or_else(|| {
                    VibexError::validation(
                        "agent_usage_time_zone_invalid",
                        "Agent usage time zone offset is invalid",
                    )
                })
            }
        }
    }

    fn local_datetime(self, timestamp_ms: i64) -> VibexResult<NaiveDateTime> {
        match self {
            Self::System => Local
                .timestamp_millis_opt(timestamp_ms)
                .single()
                .map(|value| value.naive_local()),
            Self::Fixed(offset) => offset
                .timestamp_millis_opt(timestamp_ms)
                .single()
                .map(|value| value.naive_local()),
        }
        .ok_or_else(|| {
            VibexError::validation(
                "agent_usage_timestamp_invalid",
                "Agent usage timestamp could not be represented",
            )
        })
    }

    fn timestamp_ms(self, local: NaiveDateTime) -> VibexResult<i64> {
        let direct = match self {
            Self::System => timestamp_from_local_result(Local.from_local_datetime(&local)),
            Self::Fixed(offset) => timestamp_from_local_result(offset.from_local_datetime(&local)),
        };
        if let Some(timestamp) = direct {
            return Ok(timestamp);
        }
        for minutes in 1..=180 {
            let candidate = local + Duration::minutes(minutes);
            let resolved = match self {
                Self::System => timestamp_from_local_result(Local.from_local_datetime(&candidate)),
                Self::Fixed(offset) => {
                    timestamp_from_local_result(offset.from_local_datetime(&candidate))
                }
            };
            if let Some(timestamp) = resolved {
                return Ok(timestamp);
            }
        }
        Err(VibexError::validation(
            "agent_usage_local_boundary_invalid",
            "Agent usage local time boundary could not be represented",
        ))
    }
}

fn timestamp_from_local_result<Tz: TimeZone>(
    result: LocalResult<chrono::DateTime<Tz>>,
) -> Option<i64> {
    match result {
        LocalResult::Single(value) => Some(value.timestamp_millis()),
        LocalResult::Ambiguous(first, second) => {
            Some(first.timestamp_millis().min(second.timestamp_millis()))
        }
        LocalResult::None => None,
    }
}

struct QueryBounds {
    start_at_ms: i64,
    end_at_ms: i64,
    bucket_kind: &'static str,
}

fn fact_is_in_bounds(projection: &AgentUsageFactProjection, bounds: &QueryBounds) -> bool {
    projection.fact.dispatched_at_ms >= bounds.start_at_ms
        && projection.fact.dispatched_at_ms < bounds.end_at_ms
}

fn query_bounds(
    request: &AgentUsageStatisticsRequest,
    time_zone: &ResolvedUsageTimeZone,
    now_ms: i64,
) -> VibexResult<QueryBounds> {
    if now_ms < 0 {
        return Err(VibexError::validation(
            "agent_usage_clock_invalid",
            "Agent usage query clock is invalid",
        ));
    }
    let today = time_zone.local_datetime(now_ms)?.date();
    let default_end_at_ms = now_ms.saturating_add(1);
    match request.range {
        AgentUsageRange::Today => Ok(QueryBounds {
            start_at_ms: local_midnight(*time_zone, today)?,
            end_at_ms: default_end_at_ms,
            bucket_kind: "hour",
        }),
        AgentUsageRange::Last7Days => Ok(QueryBounds {
            start_at_ms: local_midnight(*time_zone, today - Duration::days(6))?,
            end_at_ms: default_end_at_ms,
            bucket_kind: "day",
        }),
        AgentUsageRange::Last30Days => Ok(QueryBounds {
            start_at_ms: local_midnight(*time_zone, today - Duration::days(29))?,
            end_at_ms: default_end_at_ms,
            bucket_kind: "day",
        }),
        AgentUsageRange::AllTime => Ok(QueryBounds {
            start_at_ms: 0,
            end_at_ms: default_end_at_ms,
            bucket_kind: "month",
        }),
        AgentUsageRange::Custom => {
            let (start_date, end_date) = parse_custom_date_range(request)?.ok_or_else(|| {
                VibexError::validation(
                    "agent_usage_custom_range_invalid",
                    "Custom usage range requires valid start and end dates",
                )
            })?;
            let start_at_ms = local_midnight(*time_zone, start_date)?;
            let exclusive_end_ms = local_midnight(*time_zone, next_date(end_date)?)?;
            let end_at_ms = exclusive_end_ms.min(default_end_at_ms).max(start_at_ms);
            let day_count = end_date.signed_duration_since(start_date).num_days() + 1;
            let bucket_kind = if day_count <= 1 {
                "hour"
            } else if day_count <= MAX_CUSTOM_DAILY_BUCKET_DAYS {
                "day"
            } else {
                "month"
            };
            Ok(QueryBounds {
                start_at_ms,
                end_at_ms,
                bucket_kind,
            })
        }
    }
}

struct TimeBucket {
    label: String,
    start_at_ms: i64,
    end_at_ms: i64,
}

fn build_hourly_buckets_for_date(
    date: NaiveDate,
    time_zone: &ResolvedUsageTimeZone,
) -> VibexResult<Vec<TimeBucket>> {
    let start = local_midnight(*time_zone, date)?;
    let end = local_midnight(*time_zone, next_date(date)?)?;
    let mut buckets = Vec::new();
    let mut cursor = start;
    while cursor < end {
        let next = cursor.saturating_add(3_600_000).min(end);
        buckets.push(TimeBucket {
            label: time_zone
                .local_datetime(cursor)?
                .format("%H:00")
                .to_string(),
            start_at_ms: cursor,
            end_at_ms: next,
        });
        cursor = next;
    }
    Ok(buckets)
}

fn build_daily_buckets_for_span(
    first: NaiveDate,
    day_count: i64,
    time_zone: &ResolvedUsageTimeZone,
) -> VibexResult<Vec<TimeBucket>> {
    if day_count <= 0 {
        return Ok(Vec::new());
    }
    let mut buckets = Vec::with_capacity(day_count as usize);
    let mut start_at_ms = local_midnight(*time_zone, first)?;
    for index in 0..day_count {
        let date = first + Duration::days(index);
        let end_at_ms = local_midnight(*time_zone, next_date(date)?)?;
        buckets.push(TimeBucket {
            label: date.format("%Y-%m-%d").to_string(),
            start_at_ms,
            end_at_ms,
        });
        start_at_ms = end_at_ms;
    }
    Ok(buckets)
}

fn build_monthly_buckets_for_dates(
    first_date: NaiveDate,
    last_date: NaiveDate,
    time_zone: &ResolvedUsageTimeZone,
) -> VibexResult<Vec<TimeBucket>> {
    let mut month = first_date.with_day(1).ok_or_else(|| {
        VibexError::validation(
            "agent_usage_month_invalid",
            "Agent usage month boundary is invalid",
        )
    })?;
    let final_month = last_date.with_day(1).ok_or_else(|| {
        VibexError::validation(
            "agent_usage_month_invalid",
            "Agent usage month boundary is invalid",
        )
    })?;
    let mut buckets = Vec::new();
    let mut start_at_ms = local_midnight(*time_zone, month)?;
    while month <= final_month {
        let next = next_month(month)?;
        let end_at_ms = local_midnight(*time_zone, next)?;
        buckets.push(TimeBucket {
            label: month.format("%Y-%m").to_string(),
            start_at_ms,
            end_at_ms,
        });
        month = next;
        start_at_ms = end_at_ms;
    }
    Ok(buckets)
}

fn build_time_buckets(
    request: &AgentUsageStatisticsRequest,
    time_zone: &ResolvedUsageTimeZone,
    now_ms: i64,
    facts: &[&AgentUsageFactProjection],
) -> VibexResult<Vec<TimeBucket>> {
    let today = time_zone.local_datetime(now_ms)?.date();
    match request.range {
        AgentUsageRange::Today => build_hourly_buckets_for_date(today, time_zone),
        AgentUsageRange::Last7Days | AgentUsageRange::Last30Days => {
            let day_count = if request.range == AgentUsageRange::Last7Days {
                7
            } else {
                30
            };
            let first = today - Duration::days(day_count - 1);
            build_daily_buckets_for_span(first, day_count, time_zone)
        }
        AgentUsageRange::AllTime => {
            let first_date = facts
                .iter()
                .map(|projection| projection.fact.dispatched_at_ms)
                .min()
                .map(|timestamp| {
                    time_zone
                        .local_datetime(timestamp)
                        .map(|value| value.date())
                })
                .transpose()?
                .unwrap_or(today);
            build_monthly_buckets_for_dates(first_date, today, time_zone)
        }
        AgentUsageRange::Custom => {
            let (start_date, end_date) = parse_custom_date_range(request)?.ok_or_else(|| {
                VibexError::validation(
                    "agent_usage_custom_range_invalid",
                    "Custom usage range requires valid start and end dates",
                )
            })?;
            let day_count = end_date.signed_duration_since(start_date).num_days() + 1;
            if day_count <= 1 {
                build_hourly_buckets_for_date(start_date, time_zone)
            } else if day_count <= MAX_CUSTOM_DAILY_BUCKET_DAYS {
                build_daily_buckets_for_span(start_date, day_count, time_zone)
            } else {
                build_monthly_buckets_for_dates(start_date, end_date, time_zone)
            }
        }
    }
}

fn build_annual_time_buckets(
    time_zone: &ResolvedUsageTimeZone,
    now_ms: i64,
) -> VibexResult<Vec<TimeBucket>> {
    let today = time_zone.local_datetime(now_ms)?.date();
    let first = today - Duration::days(364);
    build_daily_buckets_for_span(first, 365, time_zone)
}

fn build_annual_projection(
    buckets: Vec<TimeBucket>,
    facts: &[&AgentUsageFactProjection],
    query_end_at_ms: i64,
) -> VibexResult<AgentUsageAnnualProjection> {
    let start_at_ms = buckets
        .first()
        .map(|bucket| bucket.start_at_ms)
        .unwrap_or(query_end_at_ms);
    let mut facts_by_day = vec![Vec::new(); buckets.len()];
    for projection in facts {
        let timestamp = projection.fact.dispatched_at_ms;
        let index = buckets.partition_point(|bucket| bucket.end_at_ms <= timestamp);
        if let Some(bucket) = buckets.get(index)
            && timestamp >= bucket.start_at_ms
            && timestamp < bucket.end_at_ms
        {
            facts_by_day[index].push(*projection);
        }
    }

    let days = buckets
        .into_iter()
        .zip(facts_by_day)
        .map(|(bucket, day_facts)| {
            let mut model_groups: BTreeMap<Option<String>, Vec<&AgentUsageFactProjection>> =
                BTreeMap::new();
            for projection in &day_facts {
                model_groups
                    .entry(projection.fact.model_id.clone())
                    .or_default()
                    .push(*projection);
            }
            let models = model_groups
                .into_iter()
                .map(|(model_id, model_facts)| {
                    Ok(AgentUsageDailyModelUsage {
                        label: model_facts
                            .first()
                            .map(|projection| model_label(projection))
                            .unwrap_or_else(|| "Agent default".to_string()),
                        model_id,
                        requests: model_facts.len() as u64,
                        total_tokens: total_metric(model_facts.as_slice())?,
                    })
                })
                .collect::<VibexResult<Vec<_>>>()?;
            Ok(AgentUsageAnnualDay {
                id: bucket.start_at_ms.to_string(),
                label: bucket.label,
                start_at_ms: bucket.start_at_ms,
                end_at_ms: bucket.end_at_ms,
                requests: day_facts.len() as u64,
                total_tokens: total_metric(day_facts.as_slice())?,
                models,
            })
        })
        .collect::<VibexResult<Vec<_>>>()?;

    Ok(AgentUsageAnnualProjection {
        effective_range: AgentUsageEffectiveRange {
            start_at_ms,
            end_at_ms: query_end_at_ms,
            bucket_kind: "day".to_string(),
        },
        days,
    })
}

fn build_breakdowns(
    facts: &[&AgentUsageFactProjection],
    time_zone: &ResolvedUsageTimeZone,
) -> VibexResult<AgentUsageBreakdowns> {
    type BreakdownGroupMap<'a> =
        BTreeMap<(String, String), (Option<String>, Vec<&'a AgentUsageFactProjection>)>;

    fn rank_groups(
        groups: BreakdownGroupMap<'_>,
        limit: usize,
    ) -> VibexResult<Vec<AgentUsageRankedEntry>> {
        let mut entries = groups
            .into_iter()
            .map(|((id, label), (secondary_label, group_facts))| {
                let agg = aggregate(group_facts.as_slice())?;
                Ok(AgentUsageRankedEntry {
                    id,
                    label,
                    secondary_label,
                    requests: agg.requests,
                    total_tokens: agg.total_tokens.value.unwrap_or(0),
                    input_tokens: agg.input_tokens.value.unwrap_or(0),
                    output_tokens: agg.output_tokens.value.unwrap_or(0),
                    cached_tokens: agg.cached_tokens.value.unwrap_or(0),
                })
            })
            .collect::<VibexResult<Vec<_>>>()?;
        entries.sort_by(|left, right| {
            right
                .total_tokens
                .cmp(&left.total_tokens)
                .then_with(|| right.requests.cmp(&left.requests))
                .then_with(|| left.label.cmp(&right.label))
        });
        entries.truncate(limit);
        Ok(entries)
    }

    let mut agent_groups: BreakdownGroupMap<'_> = BTreeMap::new();
    let mut model_groups: BreakdownGroupMap<'_> = BTreeMap::new();
    let mut project_groups: BreakdownGroupMap<'_> = BTreeMap::new();
    let mut session_groups: BreakdownGroupMap<'_> = BTreeMap::new();
    let mut hour_grid: [[(u64, Vec<&AgentUsageFactProjection>); 24]; 7] =
        std::array::from_fn(|_| std::array::from_fn(|_| (0, Vec::new())));

    for projection in facts {
        let fact = &projection.fact;
        agent_groups
            .entry((
                fact.agent_id.as_str().to_string(),
                projection.agent_label.clone(),
            ))
            .or_insert_with(|| (None, Vec::new()))
            .1
            .push(*projection);
        model_groups
            .entry((
                model_series_id(fact.model_id.as_deref()),
                model_label(projection),
            ))
            .or_insert_with(|| (Some(projection.agent_label.clone()), Vec::new()))
            .1
            .push(*projection);
        project_groups
            .entry((
                fact.project_id.as_str().to_string(),
                projection.project_label.clone(),
            ))
            .or_insert_with(|| (None, Vec::new()))
            .1
            .push(*projection);
        session_groups
            .entry((
                fact.session_id.as_str().to_string(),
                projection.session_label.clone(),
            ))
            .or_insert_with(|| {
                (
                    Some(format!(
                        "{} · {}",
                        projection.project_label, projection.agent_label
                    )),
                    Vec::new(),
                )
            })
            .1
            .push(*projection);

        if let Ok(local_dt) = time_zone.local_datetime(fact.dispatched_at_ms) {
            let weekday = local_dt.weekday().num_days_from_monday() as usize;
            let hour = local_dt.hour() as usize;
            if weekday < 7 && hour < 24 {
                hour_grid[weekday][hour].0 = hour_grid[weekday][hour].0.saturating_add(1);
                hour_grid[weekday][hour].1.push(*projection);
            }
        }
    }

    let mut weekday_hours = Vec::with_capacity(7 * 24);
    for (weekday, row) in hour_grid.iter().enumerate() {
        for (hour, (requests, cell_facts)) in row.iter().enumerate() {
            let total_tokens = if cell_facts.is_empty() {
                0
            } else {
                total_metric(cell_facts.as_slice())?.value.unwrap_or(0)
            };
            weekday_hours.push(AgentUsageWeekdayHourCell {
                weekday: weekday as u8,
                hour: hour as u8,
                requests: *requests,
                total_tokens,
            });
        }
    }

    Ok(AgentUsageBreakdowns {
        agents: rank_groups(agent_groups, 12)?,
        models: rank_groups(model_groups, 12)?,
        projects: rank_groups(project_groups, 12)?,
        sessions: rank_groups(session_groups, 10)?,
        weekday_hours,
    })
}

fn local_midnight(time_zone: ResolvedUsageTimeZone, date: NaiveDate) -> VibexResult<i64> {
    time_zone.timestamp_ms(date.and_hms_opt(0, 0, 0).ok_or_else(|| {
        VibexError::validation(
            "agent_usage_date_invalid",
            "Agent usage local date is invalid",
        )
    })?)
}

fn next_date(date: NaiveDate) -> VibexResult<NaiveDate> {
    date.succ_opt().ok_or_else(|| {
        VibexError::validation(
            "agent_usage_date_overflow",
            "Agent usage local date exceeded the supported range",
        )
    })
}

fn next_month(date: NaiveDate) -> VibexResult<NaiveDate> {
    let (year, month) = if date.month() == 12 {
        (date.year().saturating_add(1), 1)
    } else {
        (date.year(), date.month() + 1)
    };
    NaiveDate::from_ymd_opt(year, month, 1).ok_or_else(|| {
        VibexError::validation(
            "agent_usage_month_overflow",
            "Agent usage month exceeded the supported range",
        )
    })
}

fn matches_filters(
    projection: &AgentUsageFactProjection,
    request: &AgentUsageStatisticsRequest,
) -> bool {
    let fact = &projection.fact;
    (request.agent_ids.is_empty() || request.agent_ids.contains(&fact.agent_id))
        && (request.project_ids.is_empty() || request.project_ids.contains(&fact.project_id))
        && (request.auth_source_ids.is_empty()
            || request
                .auth_source_ids
                .iter()
                .any(|source_id| source_id == fact.auth_source.id()))
        && (request.model_ids.is_empty()
            || fact
                .model_id
                .as_ref()
                .is_some_and(|model_id| request.model_ids.contains(model_id)))
        && (request.session_ids.is_empty() || request.session_ids.contains(&fact.session_id))
}

/// How a Model row and its chart series are keyed.
///
/// A turn that disclosed no model is not a model id, so it takes a fixed key
/// of its own rather than an empty string another reading could collide with.
fn model_series_id(model_id: Option<&str>) -> String {
    model_id
        .map(str::to_string)
        .unwrap_or_else(|| "model-resolution:agent-default".to_string())
}

/// The Model of one fact, as a reader knows it.
///
/// A route model is addressed as `group/<route id>/<model>`; the id in the
/// middle is routing, not a name. The model part is the one the Provider's
/// catalogue names, and that is the name the reader picked from.
fn model_label(projection: &AgentUsageFactProjection) -> String {
    let Some(model_id) = projection.fact.model_id.as_deref() else {
        return "Agent default".to_string();
    };
    vibex_core::route_group_model_ref(model_id)
        .map(|parsed| parsed.model_id.to_string())
        .unwrap_or_else(|| model_id.to_string())
}

fn build_filter_options(facts: &[AgentUsageFactProjection]) -> AgentUsageFilterOptions {
    let mut agents = BTreeMap::new();
    let mut projects = BTreeMap::new();
    let mut auth_sources = BTreeMap::new();
    let mut models = BTreeMap::new();
    let mut sessions = BTreeMap::new();
    for projection in facts {
        let fact = &projection.fact;
        agents.insert(
            fact.agent_id.as_str().to_string(),
            projection.agent_label.clone(),
        );
        projects.insert(
            fact.project_id.as_str().to_string(),
            projection.project_label.clone(),
        );
        auth_sources.insert(
            fact.auth_source.id().to_string(),
            projection.auth_source_label.clone(),
        );
        if let Some(model_id) = fact.model_id.as_ref() {
            models.insert(model_id.clone(), model_label(projection));
        }
        sessions.insert(
            fact.session_id.as_str().to_string(),
            projection.session_label.clone(),
        );
    }
    AgentUsageFilterOptions {
        agents: filter_options(agents),
        projects: filter_options(projects),
        auth_sources: filter_options(auth_sources),
        models: filter_options(models),
        sessions: filter_options(sessions),
    }
}

fn filter_options(values: BTreeMap<String, String>) -> Vec<AgentUsageFilterOption> {
    values
        .into_iter()
        .map(|(id, label)| AgentUsageFilterOption { id, label })
        .collect()
}

fn build_dimension_rows(
    dimension: AgentUsageDimension,
    facts: &[&AgentUsageFactProjection],
    trend_buckets: &[AgentUsageTrendBucket],
) -> VibexResult<Vec<AgentUsageDimensionRow>> {
    if dimension == AgentUsageDimension::Time {
        return Ok(trend_buckets
            .iter()
            .map(|bucket| AgentUsageDimensionRow {
                id: bucket.id.clone(),
                label: bucket.label.clone(),
                aggregate: bucket.aggregate.clone(),
            })
            .collect());
    }
    let mut groups: BTreeMap<(String, String), Vec<&AgentUsageFactProjection>> = BTreeMap::new();
    for projection in facts {
        let fact = &projection.fact;
        let (id, label) = match dimension {
            AgentUsageDimension::Time => unreachable!(),
            AgentUsageDimension::Agent => (
                fact.agent_id.as_str().to_string(),
                projection.agent_label.clone(),
            ),
            AgentUsageDimension::Project => (
                fact.project_id.as_str().to_string(),
                projection.project_label.clone(),
            ),
            AgentUsageDimension::ModelProvider => (
                fact.auth_source.id().to_string(),
                projection.auth_source_label.clone(),
            ),
            AgentUsageDimension::Model => {
                let model_id = projection.fact.model_id.clone();
                (
                    model_series_id(model_id.as_deref()),
                    model_label(projection),
                )
            }
        };
        groups.entry((id, label)).or_default().push(*projection);
    }
    groups
        .into_iter()
        .map(|((id, label), facts)| {
            Ok(AgentUsageDimensionRow {
                id,
                label,
                aggregate: aggregate(facts.as_slice())?,
            })
        })
        .collect()
}

fn aggregate(facts: &[&AgentUsageFactProjection]) -> VibexResult<AgentUsageAggregate> {
    let total_requests = facts.len() as u64;
    // Turns are always countable; API requests only when an adapter reports
    // them. A turn that reports none contributes nothing rather than one, so a
    // mixed selection never presents a turn count as a request count. The
    // contributing turn count travels with the sum so consumers can tell a
    // complete per-request reading from one that covers part of the selection.
    let api_requests_reported_turns = facts
        .iter()
        .filter(|projection| projection.fact.api_requests.is_some())
        .count() as u64;
    let api_requests = facts
        .iter()
        .filter_map(|projection| projection.fact.api_requests)
        .try_fold(None::<u64>, |total, requests| {
            checked_add(total.unwrap_or(0), requests).map(Some)
        })?;
    // A request-scoped adapter breaks its turn total down for one request only,
    // so the breakdown is a floor under a turn that made several requests even
    // though every turn reported it. Saying "complete" there would be a lie.
    let breakdown_is_partial = facts.iter().any(|projection| {
        projection.fact.counter_scope.is_lower_bound()
            && projection
                .fact
                .api_requests
                .is_some_and(|requests| requests > 1)
    });
    let input_tokens =
        breakdown_metric(facts, breakdown_is_partial, effective_uncached_input_tokens)?;
    let output_tokens =
        breakdown_metric(facts, breakdown_is_partial, |fact| fact.delta.output_tokens)?;
    let cached_tokens = breakdown_metric(facts, breakdown_is_partial, |fact| {
        fact.delta.cached_read_tokens
    })?;
    let thought_tokens = breakdown_metric(facts, breakdown_is_partial, |fact| {
        fact.delta.thought_tokens
    })?;
    let cached_write_tokens = breakdown_metric(facts, breakdown_is_partial, |fact| {
        fact.delta.cached_write_tokens
    })?;
    let total_tokens = total_metric(facts)?;

    let mut cached_read = 0_u64;
    let mut denominator = 0_u64;
    let mut eligible_requests = 0_u64;
    for projection in facts {
        let fact = &projection.fact;
        if let (Some(input), Some(cached)) = (
            effective_uncached_input_tokens(fact),
            fact.delta.cached_read_tokens,
        ) {
            cached_read = checked_add(cached_read, cached)?;
            denominator = checked_add(denominator, checked_add(input, cached)?)?;
            eligible_requests = eligible_requests.saturating_add(1);
        }
    }
    let cache_coverage = if breakdown_is_partial && eligible_requests > 0 {
        AgentUsageMetricCoverage::Partial
    } else {
        metric_coverage(eligible_requests, total_requests, false)
    };
    let basis_points = if eligible_requests == 0 {
        None
    } else if denominator == 0 {
        Some(0)
    } else {
        Some(((u128::from(cached_read) * 10_000) / u128::from(denominator)) as u32)
    };
    let mut coverage = AgentUsageCoverageSummary::default();
    for projection in facts {
        match projection.fact.coverage {
            AgentUsageCoverage::Complete => coverage.complete_requests += 1,
            AgentUsageCoverage::Partial => coverage.partial_requests += 1,
            AgentUsageCoverage::BaselineOnly => coverage.baseline_only_requests += 1,
            AgentUsageCoverage::Unreported => coverage.unreported_requests += 1,
            AgentUsageCoverage::Unsupported => coverage.unsupported_requests += 1,
        }
    }
    coverage.total_requests = total_requests;
    let last_activity_at_ms = facts
        .iter()
        .map(|projection| {
            projection
                .fact
                .last_observed_at_ms
                .or(projection.fact.completed_at_ms)
                .unwrap_or(projection.fact.dispatched_at_ms)
        })
        .max();

    Ok(AgentUsageAggregate {
        requests: total_requests,
        api_requests,
        api_requests_reported_turns,
        total_tokens,
        input_tokens,
        output_tokens,
        cached_tokens,
        thought_tokens,
        cached_write_tokens,
        cache_hit_rate: AgentUsageCacheHitRate {
            basis_points,
            cached_read_tokens: cached_read,
            denominator_tokens: denominator,
            eligible_requests,
            total_requests,
            coverage: cache_coverage,
        },
        coverage,
        last_activity_at_ms,
    })
}

/// A per-token-kind metric, downgraded to partial when the underlying readings
/// cover fewer API requests than the turns they were recorded for.
fn breakdown_metric(
    facts: &[&AgentUsageFactProjection],
    is_partial: bool,
    value: impl Fn(&AgentTurnUsageFact) -> Option<u64>,
) -> VibexResult<AgentUsageMetricValue> {
    let mut computed = metric(facts, value)?;
    if is_partial && computed.value.is_some() {
        computed.coverage = AgentUsageMetricCoverage::Partial;
    }
    Ok(computed)
}

fn metric(
    facts: &[&AgentUsageFactProjection],
    value: impl Fn(&AgentTurnUsageFact) -> Option<u64>,
) -> VibexResult<AgentUsageMetricValue> {
    let mut sum = 0_u64;
    let mut known_requests = 0_u64;
    for projection in facts {
        if let Some(current) = value(&projection.fact) {
            sum = checked_add(sum, current)?;
            known_requests = known_requests.saturating_add(1);
        }
    }
    let total_requests = facts.len() as u64;
    Ok(AgentUsageMetricValue {
        value: (known_requests > 0).then_some(sum),
        coverage: metric_coverage(known_requests, total_requests, false),
        known_requests,
        derived_requests: 0,
        total_requests,
    })
}

fn total_metric(facts: &[&AgentUsageFactProjection]) -> VibexResult<AgentUsageMetricValue> {
    let mut sum = 0_u64;
    let mut known_requests = 0_u64;
    let mut derived_requests = 0_u64;
    for projection in facts {
        let fact = &projection.fact;
        let value = if let Some(total) = fact.delta.total_tokens {
            Some(total)
        } else if let (Some(input), Some(output)) =
            (fact.delta.input_tokens, fact.delta.output_tokens)
        {
            derived_requests = derived_requests.saturating_add(1);
            Some(checked_add(input, output)?)
        } else {
            None
        };
        if let Some(value) = value {
            sum = checked_add(sum, value)?;
            known_requests = known_requests.saturating_add(1);
        }
    }
    let total_requests = facts.len() as u64;
    Ok(AgentUsageMetricValue {
        value: (known_requests > 0).then_some(sum),
        coverage: metric_coverage(known_requests, total_requests, derived_requests > 0),
        known_requests,
        derived_requests,
        total_requests,
    })
}

fn metric_coverage(
    known_requests: u64,
    total_requests: u64,
    contains_derived: bool,
) -> AgentUsageMetricCoverage {
    if known_requests == 0 {
        AgentUsageMetricCoverage::Unknown
    } else if known_requests < total_requests {
        AgentUsageMetricCoverage::Partial
    } else if contains_derived {
        AgentUsageMetricCoverage::Derived
    } else {
        AgentUsageMetricCoverage::Complete
    }
}

fn checked_add(left: u64, right: u64) -> VibexResult<u64> {
    left.checked_add(right).ok_or_else(|| {
        VibexError::validation(
            "agent_usage_aggregate_overflow",
            "Agent usage aggregate exceeded the supported range",
        )
    })
}

fn sort_dimension_rows(
    rows: &mut [AgentUsageDimensionRow],
    metric: AgentUsageSortMetric,
    direction: AgentUsageSortDirection,
) {
    rows.sort_by(|left, right| {
        let left_value = sort_value(&left.aggregate, metric);
        let right_value = sort_value(&right.aggregate, metric);
        let value_order = match (left_value, right_value) {
            (Some(left), Some(right)) => {
                let order = left.cmp(&right);
                if direction == AgentUsageSortDirection::Descending {
                    order.reverse()
                } else {
                    order
                }
            }
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        value_order
            .then_with(|| left.label.to_lowercase().cmp(&right.label.to_lowercase()))
            .then_with(|| left.id.cmp(&right.id))
    });
}

fn sort_value(aggregate: &AgentUsageAggregate, metric: AgentUsageSortMetric) -> Option<u128> {
    match metric {
        AgentUsageSortMetric::Requests => Some(u128::from(aggregate.requests)),
        AgentUsageSortMetric::TotalTokens => aggregate.total_tokens.value.map(u128::from),
        AgentUsageSortMetric::InputTokens => aggregate.input_tokens.value.map(u128::from),
        AgentUsageSortMetric::OutputTokens => aggregate.output_tokens.value.map(u128::from),
        AgentUsageSortMetric::CachedTokens => aggregate.cached_tokens.value.map(u128::from),
        AgentUsageSortMetric::CacheHitRate => aggregate.cache_hit_rate.basis_points.map(u128::from),
        AgentUsageSortMetric::LastActivity => aggregate
            .last_activity_at_ms
            .and_then(|value| u128::try_from(value).ok()),
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use tempfile::tempdir;
    use vibex_core::{
        AgentId, AgentSession, AgentSessionSafety, AgentSessionState, AgentUsageCounterOrigin,
        AgentUsageCounterScope, AgentUsageDimension, AgentUsageExecution,
        AgentUsageExecutionStatus, AgentUsageExecutionStatusUpdate, AgentUsageObservation,
        AgentUsageObservationSource, AgentUsageStreamAttribution, AgentUsageTokenValues,
        ProviderProfileId, RuntimeAuthSource, RuntimeBindingId, UsageExecutionId, VibexSessionId,
        WorkspaceMode,
    };
    use vibex_db::{AgentAuthContextRepository, SessionRepository, WorkspaceRepository};

    use super::*;

    fn seeded_service() -> (tempfile::TempDir, AgentUsageService, AgentSession) {
        let directory = tempdir().unwrap();
        let database_path = directory.path().join("usage.db");
        let workspace_root = directory.path().join("workspace");
        std::fs::create_dir_all(&workspace_root).unwrap();
        let mut connection = open_database(&database_path).unwrap();
        apply_migrations(&mut connection).unwrap();
        let (project, workspace) = WorkspaceRepository::ensure(
            &connection,
            &workspace_root,
            WorkspaceMode::CurrentCheckout,
        )
        .unwrap();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: "Usage test".to_string(),
            project_id: project.id,
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse("opencode").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 1,
            updated_at_ms: 1,
            last_message_at_ms: 1,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        SessionRepository::insert(&connection, &session).unwrap();
        (
            directory,
            AgentUsageService::new(database_path).unwrap(),
            session,
        )
    }

    fn dispatched_at(hour: u32) -> i64 {
        timestamp(2026, 7, 31, hour, 0)
    }

    fn timestamp(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
        Utc.with_ymd_and_hms(year, month, day, hour, minute, 0)
            .single()
            .unwrap()
            .timestamp_millis()
    }

    fn insert_session(
        directory: &tempfile::TempDir,
        service: &AgentUsageService,
        name: &str,
        agent_id: &str,
    ) -> AgentSession {
        let workspace_root = directory.path().join(name);
        std::fs::create_dir_all(&workspace_root).unwrap();
        let connection = open_database(service.database_path()).unwrap();
        let (project, workspace) = WorkspaceRepository::ensure(
            &connection,
            &workspace_root,
            WorkspaceMode::CurrentCheckout,
        )
        .unwrap();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: format!("Usage {name}"),
            project_id: project.id,
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse(agent_id).unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 1,
            updated_at_ms: 1,
            last_message_at_ms: 1,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        SessionRepository::insert(&connection, &session).unwrap();
        session
    }

    fn stream(
        service: &AgentUsageService,
        session: &AgentSession,
        agent_id: &str,
        provider_profile_id: ProviderProfileId,
        model_id: &str,
    ) -> AgentUsageStreamAttribution {
        let stream = AgentUsageStreamAttribution {
            session_id: session.id.clone(),
            binding_id: RuntimeBindingId::new(),
            activation_generation: 1,
            agent_id: AgentId::parse(agent_id).unwrap(),
            auth_source: vibex_core::RuntimeAuthSource::provider_profile(
                provider_profile_id.clone(),
            ),
            auth_source_revision: 1,
            model_id: Some(model_id.to_string()),
        };
        let connection = open_database(service.database_path()).unwrap();
        let migration_applied_at_ms = connection
            .query_row(
                "SELECT applied_at_ms FROM schema_migrations WHERE version = 31",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        connection
            .execute(
                "
                INSERT INTO session_runtime_bindings (
                    binding_id, session_id, agent_id, transport_kind, adapter_id, adapter_version,
                    adapter_compatibility_identity, provider_profile_id, profile_revision,
                    auth_source_kind, auth_source_id, auth_source_revision, native_state_home_id,
                    process_spawn_fingerprint, session_runtime_config_state_json, binding_state,
                    activation_generation, created_at_ms, updated_at_ms,
                    usage_zero_baseline_state
                ) VALUES (
                    ?1, ?2, ?3, 'acp', 'usage-test-adapter', '1.0.0',
                    'usage-test-compatibility', ?4, 1, 'provider_profile', ?4, 1,
                    'usage-test-home',
                    'usage-test-fingerprint', '{}', 'current', 1, ?5, ?5, 'available'
                )
                ",
                rusqlite::params![
                    stream.binding_id.as_str(),
                    stream.session_id.as_str(),
                    stream.agent_id.as_str(),
                    provider_profile_id.as_str(),
                    migration_applied_at_ms.saturating_add(1),
                ],
            )
            .unwrap();
        stream
    }

    fn agent_default_stream(
        service: &AgentUsageService,
        session: &AgentSession,
    ) -> AgentUsageStreamAttribution {
        let connection = open_database(service.database_path()).unwrap();
        let auth_context =
            AgentAuthContextRepository::ensure_default(&connection, &session.agent_id).unwrap();
        let stream = AgentUsageStreamAttribution {
            session_id: session.id.clone(),
            binding_id: RuntimeBindingId::new(),
            activation_generation: 1,
            agent_id: session.agent_id.clone(),
            auth_source: RuntimeAuthSource::agent_account(auth_context.id.clone()),
            auth_source_revision: auth_context.revision,
            model_id: None,
        };
        let migration_applied_at_ms = connection
            .query_row(
                "SELECT applied_at_ms FROM schema_migrations WHERE version = 31",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        connection
            .execute(
                "
                INSERT INTO session_runtime_bindings (
                    binding_id, session_id, agent_id, transport_kind, adapter_id, adapter_version,
                    adapter_compatibility_identity, provider_profile_id, profile_revision,
                    auth_source_kind, auth_source_id, auth_source_revision, native_state_home_id,
                    process_spawn_fingerprint, session_runtime_config_state_json, binding_state,
                    activation_generation, created_at_ms, updated_at_ms,
                    usage_zero_baseline_state
                ) VALUES (
                    ?1, ?2, ?3, 'acp', 'usage-test-adapter', '1.0.0',
                    'usage-test-compatibility', NULL, NULL, 'agent_account', ?4, ?5,
                    'usage-test-agent-default-home', 'usage-test-agent-default-fingerprint', '{}',
                    'current', 1, ?6, ?6, 'available'
                )
                ",
                rusqlite::params![
                    stream.binding_id.as_str(),
                    stream.session_id.as_str(),
                    stream.agent_id.as_str(),
                    auth_context.id.as_str(),
                    auth_context.revision,
                    migration_applied_at_ms.saturating_add(1),
                ],
            )
            .unwrap();
        stream
    }

    fn execution(
        service: &AgentUsageService,
        session: &AgentSession,
        stream: &AgentUsageStreamAttribution,
        hour: u32,
    ) -> AgentUsageExecution {
        execution_at(service, session, stream, dispatched_at(hour))
    }

    fn execution_at(
        _service: &AgentUsageService,
        session: &AgentSession,
        stream: &AgentUsageStreamAttribution,
        dispatched_at_ms: i64,
    ) -> AgentUsageExecution {
        AgentUsageExecution {
            usage_execution_id: UsageExecutionId::new(),
            message_submission_id: None,
            project_id: session.project_id.clone(),
            workspace_id: session.workspace_id.clone(),
            stream: stream.clone(),
            dispatched_at_ms,
        }
    }

    fn dispatched_event(execution: AgentUsageExecution) -> AgentUsageTelemetryEvent {
        AgentUsageTelemetryEvent::ExecutionDispatched {
            execution,
            counter_origin: AgentUsageCounterOrigin::KnownZero,
        }
    }

    fn zero_baseline_state(
        service: &AgentUsageService,
        stream: &AgentUsageStreamAttribution,
    ) -> (String, Option<String>, Option<i64>) {
        let connection = open_database(service.database_path()).unwrap();
        connection
            .query_row(
                "SELECT usage_zero_baseline_state, usage_zero_baseline_execution_id,
                        usage_zero_baseline_activation_generation
                 FROM session_runtime_bindings WHERE binding_id = ?1",
                rusqlite::params![stream.binding_id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap()
    }

    fn observation(
        execution: AgentUsageExecution,
        sequence: u64,
        input: u64,
        output: u64,
        cached: u64,
        total: u64,
    ) -> AgentUsageObservation {
        AgentUsageObservation {
            stream: execution.stream.clone(),
            execution: Some(execution.clone()),
            counter_origin: AgentUsageCounterOrigin::KnownZero,
            counter_scope: AgentUsageCounterScope::Session,
            observation_sequence: sequence,
            cumulative: AgentUsageTokenValues {
                input_tokens: Some(input),
                output_tokens: Some(output),
                cached_read_tokens: Some(cached),
                total_tokens: Some(total),
                ..AgentUsageTokenValues::default()
            },
            context_window_used_tokens: Some(input + output),
            context_window_size_tokens: Some(200_000),
            source: AgentUsageObservationSource::PromptResponse,
            observed_at_ms: execution.dispatched_at_ms + 100,
        }
    }

    fn fixed_request(range: AgentUsageRange) -> AgentUsageStatisticsRequest {
        AgentUsageStatisticsRequest {
            range,
            time_zone: AgentUsageTimeZone::FixedOffset { offset_minutes: 0 },
            ..AgentUsageStatisticsRequest::default()
        }
    }

    #[test]
    fn latest_token_usage_restores_current_binding_snapshot() {
        let (_directory, service, session) = seeded_service();
        let stream = stream(
            &service,
            &session,
            session.agent_id.as_str(),
            ProviderProfileId::new(),
            "test-model",
        );
        let observed_execution = execution(&service, &session, &stream, 9);
        service
            .apply_telemetry_event(dispatched_event(observed_execution.clone()))
            .unwrap();
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(observation(
                observed_execution,
                1,
                600,
                400,
                300,
                1_000,
            )))
            .unwrap();

        let later_unobserved = execution(&service, &session, &stream, 10);
        service
            .apply_telemetry_event(dispatched_event(later_unobserved.clone()))
            .unwrap();
        let connection = open_database(service.database_path()).unwrap();
        connection
            .execute(
                "UPDATE agent_sessions SET current_binding_id = ?2 WHERE session_id = ?1",
                rusqlite::params![session.id.as_str(), stream.binding_id.as_str()],
            )
            .unwrap();

        let restored = service
            .latest_token_usage(&session.id, None)
            .unwrap()
            .unwrap();
        assert_eq!(restored.input_tokens, Some(600));
        assert_eq!(restored.output_tokens, Some(400));
        assert_eq!(restored.cached_read_tokens, Some(300));
        assert_eq!(restored.total_tokens, Some(1_000));
        assert_eq!(restored.context_window_used_tokens, Some(1_000));
        assert_eq!(restored.context_window_size_tokens, Some(200_000));

        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(observation(
                later_unobserved,
                2,
                700,
                450,
                325,
                1_150,
            )))
            .unwrap();
        assert_eq!(
            service
                .latest_token_usage(&session.id, Some(&stream.binding_id))
                .unwrap()
                .unwrap()
                .input_tokens,
            Some(700)
        );
        assert_eq!(
            service
                .latest_token_usage(&session.id, Some(&RuntimeBindingId::new()))
                .unwrap(),
            None
        );
    }

    #[test]
    fn cumulative_telemetry_queries_exact_deltas_and_local_hour_buckets() {
        let (_directory, service, session) = seeded_service();
        let stream = stream(
            &service,
            &session,
            session.agent_id.as_str(),
            ProviderProfileId::new(),
            "test-model",
        );
        let samples = [
            (9, 1_000, 600, 400, 300),
            (10, 1_800, 1_000, 800, 500),
            (11, 2_500, 1_400, 1_100, 700),
        ];
        for (index, (hour, total, input, output, cached)) in samples.into_iter().enumerate() {
            let execution = execution(&service, &session, &stream, hour);
            let completed_at_ms = execution.dispatched_at_ms + 200;
            assert!(
                service
                    .apply_telemetry_event(dispatched_event(execution.clone()))
                    .unwrap()
            );
            assert!(
                service
                    .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(observation(
                        execution.clone(),
                        index as u64 + 1,
                        input,
                        output,
                        cached,
                        total,
                    )))
                    .unwrap()
            );
            assert!(
                service
                    .apply_telemetry_event(AgentUsageTelemetryEvent::ExecutionStatus(
                        AgentUsageExecutionStatusUpdate {
                            execution,
                            status: AgentUsageExecutionStatus::Completed,
                            completed_at_ms,
                        }
                    ))
                    .unwrap()
            );
        }

        let request = AgentUsageStatisticsRequest {
            range: AgentUsageRange::Today,
            session_ids: vec![session.id.clone()],
            time_zone: AgentUsageTimeZone::FixedOffset { offset_minutes: 0 },
            ..AgentUsageStatisticsRequest::default()
        };
        let statistics = service
            .query_statistics_at(request, dispatched_at(12))
            .unwrap();
        assert_eq!(statistics.totals.requests, 3);
        assert_eq!(statistics.totals.total_tokens.value, Some(2_500));
        assert_eq!(statistics.totals.input_tokens.value, Some(1_400));
        assert_eq!(statistics.totals.output_tokens.value, Some(1_100));
        assert_eq!(statistics.totals.cached_tokens.value, Some(700));
        assert_eq!(statistics.totals.cache_hit_rate.basis_points, Some(3_333));
        assert_eq!(statistics.trend_buckets.len(), 24);
        assert_eq!(
            statistics
                .trend_buckets
                .iter()
                .map(|bucket| bucket.aggregate.requests)
                .sum::<u64>(),
            3
        );
        assert_eq!(statistics.filter_options.sessions.len(), 1);
    }

    #[test]
    fn agent_default_usage_has_no_synthetic_model_but_remains_visible() {
        let (_directory, service, session) = seeded_service();
        let stream = agent_default_stream(&service, &session);
        let execution = execution(&service, &session, &stream, 9);
        service
            .apply_telemetry_event(dispatched_event(execution.clone()))
            .unwrap();
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(observation(
                execution.clone(),
                1,
                60,
                40,
                20,
                100,
            )))
            .unwrap();

        let connection = open_database(service.database_path()).unwrap();
        let fact = AgentUsageRepository::get_fact(&connection, &execution.usage_execution_id)
            .unwrap()
            .unwrap();
        assert_eq!(fact.model_id, None);
        let checkpoint_model: Option<String> = connection
            .query_row(
                "SELECT last_model_id FROM agent_usage_checkpoints WHERE binding_id = ?1",
                rusqlite::params![stream.binding_id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(checkpoint_model, None);

        let statistics = service
            .query_statistics_at(
                AgentUsageStatisticsRequest {
                    dimension: AgentUsageDimension::Model,
                    ..fixed_request(AgentUsageRange::Today)
                },
                dispatched_at(12),
            )
            .unwrap();
        assert_eq!(statistics.totals.requests, 1);
        assert_eq!(statistics.totals.total_tokens.value, Some(100));
        assert!(statistics.filter_options.models.is_empty());
        assert_eq!(statistics.dimension_rows.len(), 1);
        assert_eq!(
            statistics.dimension_rows[0].id,
            "model-resolution:agent-default"
        );
        assert_eq!(statistics.dimension_rows[0].label, "Agent default");
        assert_eq!(statistics.dimension_rows[0].aggregate.requests, 1);
        assert_eq!(
            statistics.dimension_rows[0].aggregate.total_tokens.value,
            Some(100)
        );

        let annual = statistics.annual.unwrap();
        let day = annual
            .days
            .iter()
            .find(|day| day.label == "2026-07-31")
            .unwrap();
        assert_eq!(day.models.len(), 1);
        assert_eq!(day.models[0].model_id, None);
        assert_eq!(day.models[0].label, "Agent default");
        assert_eq!(day.models[0].requests, 1);
        assert_eq!(day.models[0].total_tokens.value, Some(100));
    }

    /// A route group's usage is filed under its name, never its id.
    ///
    /// The auth source of a route turn is `model_route_<hex>`, which READMEs
    /// nothing about; the group's name is what the reader authored, and its
    /// model arrives as the gateway address `group/<id>/<model>`. The Model
    /// dimension and filter must show the model alone, exactly like the picker
    /// the turn was chosen in.
    #[test]
    fn a_route_groups_usage_reads_by_its_name_and_bare_model() {
        let (_directory, service, session) = seeded_service();
        let route_id = vibex_core::ModelRouteId::new();
        let connection = open_database(service.database_path()).unwrap();
        let provider = vibex_core::ModelProviderProfile {
            display_name: "DeepSeek".to_string(),
            status: vibex_core::ModelProviderProfileStatus::Enabled,
            created_at_ms: 1,
            updated_at_ms: 1,
            ..vibex_core::ModelProviderProfile::default()
        };
        vibex_db::ModelProviderProfileRepository::insert(&connection, &provider).unwrap();
        let route = vibex_core::ModelRoute {
            id: route_id.clone(),
            display_name: "Fast".to_string(),
            agent_model_id: Some("fast-model".to_string()),
            kind: vibex_core::RouteKind::ModelGroup,
            members: vec![vibex_core::ModelRouteMember::new(
                provider.id.clone(),
                "upstream-model",
                0,
            )],
            ..vibex_core::ModelRoute::default()
        };
        vibex_db::ModelRouteRepository::insert(&connection, &route).unwrap();

        let migration_applied_at_ms = connection
            .query_row(
                "SELECT applied_at_ms FROM schema_migrations WHERE version = 31",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        let stream = AgentUsageStreamAttribution {
            session_id: session.id.clone(),
            binding_id: RuntimeBindingId::new(),
            activation_generation: 1,
            agent_id: session.agent_id.clone(),
            auth_source: RuntimeAuthSource::model_route(route_id.clone()),
            auth_source_revision: 1,
            model_id: Some(format!("group/{}/fast-model", route_id.as_str())),
        };
        connection
            .execute(
                "
                INSERT INTO session_runtime_bindings (
                    binding_id, session_id, agent_id, transport_kind, adapter_id, adapter_version,
                    adapter_compatibility_identity, provider_profile_id, profile_revision,
                    auth_source_kind, auth_source_id, auth_source_revision, native_state_home_id,
                    process_spawn_fingerprint, session_runtime_config_state_json, binding_state,
                    activation_generation, created_at_ms, updated_at_ms,
                    usage_zero_baseline_state
                ) VALUES (
                    ?1, ?2, ?3, 'acp', 'usage-test-adapter', '1.0.0',
                    'usage-test-compatibility', NULL, NULL, 'model_route', ?4, 1,
                    'usage-test-home',
                    'usage-test-fingerprint', '{}', 'current', 1, ?5, ?5, 'available'
                )
                ",
                rusqlite::params![
                    stream.binding_id.as_str(),
                    stream.session_id.as_str(),
                    stream.agent_id.as_str(),
                    route_id.as_str(),
                    migration_applied_at_ms.saturating_add(1),
                ],
            )
            .unwrap();

        let execution = execution(&service, &session, &stream, 9);
        service
            .apply_telemetry_event(dispatched_event(execution.clone()))
            .unwrap();
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(observation(
                execution, 1, 60, 40, 20, 100,
            )))
            .unwrap();

        let statistics = service
            .query_statistics_at(
                AgentUsageStatisticsRequest {
                    dimension: AgentUsageDimension::Model,
                    ..fixed_request(AgentUsageRange::Today)
                },
                dispatched_at(12),
            )
            .unwrap();
        assert_eq!(statistics.filter_options.auth_sources.len(), 1);
        assert_eq!(statistics.filter_options.auth_sources[0].label, "Fast");
        assert_eq!(statistics.filter_options.models[0].label, "fast-model");
        assert_eq!(statistics.dimension_rows[0].label, "fast-model");
        assert_eq!(
            statistics.dimension_rows[0].id,
            format!("group/{}/fast-model", route_id.as_str()),
        );
        let day = statistics
            .annual
            .as_ref()
            .unwrap()
            .days
            .iter()
            .find(|day| day.label == "2026-07-31")
            .unwrap();
        assert_eq!(day.models[0].label, "fast-model");

        // The source filter matches the route id the fact carries.
        let filtered = service
            .query_statistics_at(
                AgentUsageStatisticsRequest {
                    auth_source_ids: vec![route_id.as_str().to_string()],
                    ..fixed_request(AgentUsageRange::Today)
                },
                dispatched_at(12),
            )
            .unwrap();
        assert_eq!(filtered.totals.requests, 1);
        let unrelated = service
            .query_statistics_at(
                AgentUsageStatisticsRequest {
                    auth_source_ids: vec![ProviderProfileId::new().as_str().to_string()],
                    ..fixed_request(AgentUsageRange::Today)
                },
                dispatched_at(12),
            )
            .unwrap();
        assert_eq!(unrelated.totals.requests, 0);
    }

    #[test]
    fn zero_baseline_is_claimed_only_after_execution_dispatch() {
        let (_directory, service, session) = seeded_service();
        let stream = stream(
            &service,
            &session,
            session.agent_id.as_str(),
            ProviderProfileId::new(),
            "dispatch-claim-model",
        );
        let execution = execution(&service, &session, &stream, 9);

        assert_eq!(
            zero_baseline_state(&service, &stream),
            ("available".to_string(), None, None)
        );
        assert!(
            service
                .apply_telemetry_event(dispatched_event(execution.clone()))
                .unwrap()
        );
        assert_eq!(
            zero_baseline_state(&service, &stream),
            (
                "claimed".to_string(),
                Some(execution.usage_execution_id.to_string()),
                Some(stream.activation_generation),
            )
        );
    }

    #[test]
    fn total_fallback_is_derived_only_when_input_and_output_are_known() {
        let (_directory, service, session) = seeded_service();
        let stream = stream(
            &service,
            &session,
            session.agent_id.as_str(),
            ProviderProfileId::new(),
            "partial-model",
        );
        let execution = execution(&service, &session, &stream, 9);
        service
            .apply_telemetry_event(dispatched_event(execution.clone()))
            .unwrap();
        let mut partial = observation(execution, 1, 700, 300, 200, 1_000);
        partial.cumulative.total_tokens = None;
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(partial))
            .unwrap();

        let statistics = service
            .query_statistics_at(
                AgentUsageStatisticsRequest {
                    range: AgentUsageRange::Today,
                    time_zone: AgentUsageTimeZone::FixedOffset { offset_minutes: 0 },
                    ..AgentUsageStatisticsRequest::default()
                },
                dispatched_at(12),
            )
            .unwrap();
        assert_eq!(statistics.totals.total_tokens.value, Some(1_000));
        assert_eq!(statistics.totals.total_tokens.derived_requests, 1);
        assert_eq!(
            statistics.totals.total_tokens.coverage,
            AgentUsageMetricCoverage::Derived
        );
    }

    #[test]
    fn dispatched_request_without_tokens_remains_counted_and_unknown() {
        let (_directory, service, session) = seeded_service();
        let stream = stream(
            &service,
            &session,
            session.agent_id.as_str(),
            ProviderProfileId::new(),
            "silent-model",
        );
        let execution = execution(&service, &session, &stream, 9);
        service
            .apply_telemetry_event(dispatched_event(execution.clone()))
            .unwrap();
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::ExecutionStatus(
                AgentUsageExecutionStatusUpdate {
                    execution,
                    status: AgentUsageExecutionStatus::Completed,
                    completed_at_ms: dispatched_at(9) + 200,
                },
            ))
            .unwrap();

        let statistics = service
            .query_statistics_at(fixed_request(AgentUsageRange::Today), dispatched_at(12))
            .unwrap();
        assert_eq!(statistics.totals.requests, 1);
        for metric in [
            &statistics.totals.total_tokens,
            &statistics.totals.input_tokens,
            &statistics.totals.output_tokens,
            &statistics.totals.cached_tokens,
            &statistics.totals.thought_tokens,
            &statistics.totals.cached_write_tokens,
        ] {
            assert_eq!(metric.value, None);
            assert_eq!(metric.coverage, AgentUsageMetricCoverage::Unknown);
            assert_eq!(metric.known_requests, 0);
            assert_eq!(metric.derived_requests, 0);
            assert_eq!(metric.total_requests, 1);
        }
        assert_eq!(statistics.totals.cache_hit_rate.basis_points, None);
        assert_eq!(
            statistics.totals.cache_hit_rate.coverage,
            AgentUsageMetricCoverage::Unknown
        );
        assert_eq!(statistics.totals.coverage.unreported_requests, 1);
        let annual = statistics.annual.expect("annual projection");
        let today = annual
            .days
            .iter()
            .find(|day| day.label == "2026-07-31")
            .expect("today annual bucket");
        assert_eq!(today.requests, 1);
        assert_eq!(today.total_tokens.value, None);
        assert_eq!(today.models.len(), 1);
        assert_eq!(today.models[0].total_tokens.value, None);
        let empty = annual
            .days
            .iter()
            .find(|day| day.label == "2026-07-30")
            .expect("empty annual bucket");
        assert_eq!(empty.requests, 0);
        assert_eq!(empty.total_tokens.value, None);
    }

    #[test]
    fn ranges_use_inclusive_local_starts_and_exclusive_query_ends() {
        let (_directory, service, session) = seeded_service();
        let stream = stream(
            &service,
            &session,
            session.agent_id.as_str(),
            ProviderProfileId::new(),
            "range-model",
        );
        let timestamps = [
            timestamp(2026, 6, 15, 12, 0),
            timestamp(2026, 7, 1, 23, 59),
            timestamp(2026, 7, 2, 0, 0),
            timestamp(2026, 7, 24, 23, 59),
            timestamp(2026, 7, 25, 0, 0),
            timestamp(2026, 7, 30, 23, 59),
            timestamp(2026, 7, 31, 0, 0),
        ];
        for dispatched_at_ms in timestamps {
            let execution = execution_at(&service, &session, &stream, dispatched_at_ms);
            service
                .apply_telemetry_event(dispatched_event(execution))
                .unwrap();
        }
        let now = dispatched_at(12);
        let cases = [
            (AgentUsageRange::Today, 1, 24, "hour"),
            (AgentUsageRange::Last7Days, 3, 7, "day"),
            (AgentUsageRange::Last30Days, 5, 30, "day"),
            (AgentUsageRange::AllTime, 7, 2, "month"),
        ];
        for (range, requests, buckets, bucket_kind) in cases {
            let statistics = service
                .query_statistics_at(fixed_request(range), now)
                .unwrap();
            assert_eq!(statistics.totals.requests, requests, "range {range:?}");
            assert_eq!(statistics.trend_buckets.len(), buckets, "range {range:?}");
            assert_eq!(statistics.effective_range.bucket_kind, bucket_kind);
            assert_eq!(
                statistics
                    .trend_buckets
                    .iter()
                    .map(|bucket| bucket.aggregate.requests)
                    .sum::<u64>(),
                requests,
                "range {range:?}"
            );
        }

        // Single-day custom range -> 24 hourly buckets
        let single_day = service
            .query_statistics_at(
                AgentUsageStatisticsRequest {
                    range: AgentUsageRange::Custom,
                    custom_start_date: Some("2026-07-25".to_string()),
                    custom_end_date: Some("2026-07-25".to_string()),
                    ..fixed_request(AgentUsageRange::Custom)
                },
                now,
            )
            .unwrap();
        assert_eq!(single_day.totals.requests, 1);
        assert_eq!(single_day.trend_buckets.len(), 24);
        assert_eq!(single_day.effective_range.bucket_kind, "hour");
        // Annual projection still includes events after the custom end date.
        assert_eq!(
            single_day
                .annual
                .as_ref()
                .unwrap()
                .days
                .iter()
                .map(|day| day.requests)
                .sum::<u64>(),
            7
        );

        // Multi-day custom range -> daily buckets
        let multi_day = service
            .query_statistics_at(
                AgentUsageStatisticsRequest {
                    range: AgentUsageRange::Custom,
                    custom_start_date: Some("2026-07-02".to_string()),
                    custom_end_date: Some("2026-07-25".to_string()),
                    ..fixed_request(AgentUsageRange::Custom)
                },
                now,
            )
            .unwrap();
        assert_eq!(multi_day.totals.requests, 3);
        assert_eq!(multi_day.trend_buckets.len(), 24);
        assert_eq!(multi_day.effective_range.bucket_kind, "day");

        // Long custom range (> 93 days) -> monthly buckets
        let long_span = service
            .query_statistics_at(
                AgentUsageStatisticsRequest {
                    range: AgentUsageRange::Custom,
                    custom_start_date: Some("2026-04-01".to_string()),
                    custom_end_date: Some("2026-07-31".to_string()),
                    ..fixed_request(AgentUsageRange::Custom)
                },
                now,
            )
            .unwrap();
        assert_eq!(long_span.totals.requests, 7);
        assert_eq!(long_span.trend_buckets.len(), 4);
        assert_eq!(long_span.effective_range.bucket_kind, "month");

        // Invalid custom ranges are rejected with validation errors
        assert!(
            service
                .query_statistics_at(fixed_request(AgentUsageRange::Custom), now)
                .is_err()
        );
        assert!(
            service
                .query_statistics_at(
                    AgentUsageStatisticsRequest {
                        range: AgentUsageRange::Custom,
                        custom_start_date: Some("2026-07-30".to_string()),
                        custom_end_date: Some("2026-07-25".to_string()),
                        ..fixed_request(AgentUsageRange::Custom)
                    },
                    now,
                )
                .is_err()
        );
    }

    #[test]
    fn annual_projection_is_fixed_to_365_days_independent_of_selected_range() {
        let (_directory, service, session) = seeded_service();
        let stream = stream(
            &service,
            &session,
            session.agent_id.as_str(),
            ProviderProfileId::new(),
            "annual-model",
        );
        let execution = execution_at(&service, &session, &stream, timestamp(2025, 8, 15, 9, 0));
        service
            .apply_telemetry_event(dispatched_event(execution.clone()))
            .unwrap();
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(observation(
                execution, 1, 60, 40, 20, 100,
            )))
            .unwrap();

        let now = dispatched_at(12);
        for (range, selected_requests) in [
            (AgentUsageRange::Today, 0),
            (AgentUsageRange::Last7Days, 0),
            (AgentUsageRange::AllTime, 1),
        ] {
            let statistics = service
                .query_statistics_at(fixed_request(range), now)
                .unwrap();
            assert_eq!(statistics.totals.requests, selected_requests);
            assert_eq!(statistics.filter_options.models[0].id, "annual-model");
            let annual = statistics.annual.expect("annual projection");
            assert_eq!(annual.effective_range.bucket_kind, "day");
            assert_eq!(annual.days.len(), 365);
            assert_eq!(annual.days.first().unwrap().label, "2025-08-01");
            assert_eq!(annual.days.last().unwrap().label, "2026-07-31");
            assert_eq!(annual.days.iter().map(|day| day.requests).sum::<u64>(), 1);
            let used_day = annual
                .days
                .iter()
                .find(|day| day.label == "2025-08-15")
                .unwrap();
            assert_eq!(used_day.total_tokens.value, Some(100));
            assert_eq!(used_day.models[0].model_id.as_deref(), Some("annual-model"));
            assert_eq!(used_day.models[0].requests, 1);
        }
    }

    #[test]
    fn five_dimensions_and_cross_filters_use_exact_attribution() {
        let (directory, service, first_session) = seeded_service();
        let second_session = insert_session(&directory, &service, "second-workspace", "claude");
        let first_profile = ProviderProfileId::new();
        let second_profile = ProviderProfileId::new();
        let first_stream = stream(
            &service,
            &first_session,
            "opencode",
            first_profile.clone(),
            "model-one",
        );
        let second_stream = stream(
            &service,
            &second_session,
            "claude",
            second_profile.clone(),
            "model-two",
        );
        let first_execution = execution(&service, &first_session, &first_stream, 9);
        let second_execution = execution(&service, &second_session, &second_stream, 10);
        service
            .apply_telemetry_event(dispatched_event(first_execution.clone()))
            .unwrap();
        service
            .apply_telemetry_event(dispatched_event(second_execution.clone()))
            .unwrap();
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(observation(
                first_execution,
                1,
                60,
                40,
                20,
                100,
            )))
            .unwrap();
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(observation(
                second_execution,
                1,
                120,
                80,
                40,
                200,
            )))
            .unwrap();

        let now = dispatched_at(12);
        for (dimension, expected_rows) in [
            (AgentUsageDimension::Time, 24),
            (AgentUsageDimension::Agent, 2),
            (AgentUsageDimension::Project, 2),
            (AgentUsageDimension::ModelProvider, 2),
            (AgentUsageDimension::Model, 2),
        ] {
            let statistics = service
                .query_statistics_at(
                    AgentUsageStatisticsRequest {
                        dimension,
                        ..fixed_request(AgentUsageRange::Today)
                    },
                    now,
                )
                .unwrap();
            assert_eq!(statistics.dimension_rows.len(), expected_rows);
            assert_eq!(statistics.totals.requests, 2);
        }

        let filtered = service
            .query_statistics_at(
                AgentUsageStatisticsRequest {
                    agent_ids: vec![first_stream.agent_id.clone()],
                    project_ids: vec![first_session.project_id.clone()],
                    auth_source_ids: vec![first_profile.as_str().to_string()],
                    model_ids: vec![first_stream.model_id.clone().unwrap()],
                    session_ids: vec![first_session.id.clone()],
                    ..fixed_request(AgentUsageRange::Today)
                },
                now,
            )
            .unwrap();
        assert_eq!(filtered.totals.requests, 1);
        assert_eq!(filtered.totals.total_tokens.value, Some(100));
        assert_eq!(
            filtered
                .annual
                .as_ref()
                .unwrap()
                .days
                .iter()
                .map(|day| day.requests)
                .sum::<u64>(),
            1
        );
        assert_eq!(filtered.filter_options.agents.len(), 2);
        assert_eq!(filtered.filter_options.projects.len(), 2);
        assert_eq!(filtered.filter_options.auth_sources.len(), 2);
        assert_eq!(filtered.filter_options.models.len(), 2);
        assert_eq!(filtered.filter_options.sessions.len(), 2);

        let mismatch = service
            .query_statistics_at(
                AgentUsageStatisticsRequest {
                    agent_ids: vec![first_stream.agent_id],
                    project_ids: vec![second_session.project_id],
                    ..fixed_request(AgentUsageRange::Today)
                },
                now,
            )
            .unwrap();
        assert_eq!(mismatch.totals.requests, 0);
    }

    #[test]
    fn token_sorting_is_directional_deterministic_and_keeps_unknown_last() {
        let (_directory, service, session) = seeded_service();
        for (agent_id, total) in [("agent-b", 200), ("agent-aa", 100), ("agent-a", 100)] {
            let stream = stream(
                &service,
                &session,
                agent_id,
                ProviderProfileId::new(),
                "sort-model",
            );
            let execution = execution(&service, &session, &stream, 9);
            service
                .apply_telemetry_event(dispatched_event(execution.clone()))
                .unwrap();
            service
                .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(observation(
                    execution,
                    1,
                    total / 2,
                    total / 2,
                    total / 4,
                    total,
                )))
                .unwrap();
        }
        let unknown_stream = stream(
            &service,
            &session,
            "agent-c",
            ProviderProfileId::new(),
            "sort-model",
        );
        let unknown_execution = execution(&service, &session, &unknown_stream, 10);
        service
            .apply_telemetry_event(dispatched_event(unknown_execution))
            .unwrap();

        let query = |direction| {
            service
                .query_statistics_at(
                    AgentUsageStatisticsRequest {
                        dimension: AgentUsageDimension::Agent,
                        sort_metric: AgentUsageSortMetric::TotalTokens,
                        sort_direction: direction,
                        ..fixed_request(AgentUsageRange::Today)
                    },
                    dispatched_at(12),
                )
                .unwrap()
                .dimension_rows
                .into_iter()
                .map(|row| row.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            query(AgentUsageSortDirection::Descending),
            ["agent-b", "agent-a", "agent-aa", "agent-c"]
        );
        assert_eq!(
            query(AgentUsageSortDirection::Ascending),
            ["agent-a", "agent-aa", "agent-b", "agent-c"]
        );
    }

    #[test]
    fn partial_reporting_and_cache_hit_rate_keep_eligible_request_coverage() {
        let (_directory, service, session) = seeded_service();
        for (index, (input, output, cached, thought, cached_write, total)) in
            [(100, 50, 50, 10, 20, 150), (200, 100, 100, 20, 40, 300)]
                .into_iter()
                .enumerate()
        {
            let stream = stream(
                &service,
                &session,
                session.agent_id.as_str(),
                ProviderProfileId::new(),
                &format!("coverage-model-{index}"),
            );
            let execution = execution(&service, &session, &stream, 9 + index as u32);
            service
                .apply_telemetry_event(dispatched_event(execution.clone()))
                .unwrap();
            let mut complete = observation(execution, 1, input, output, cached, total);
            complete.cumulative.thought_tokens = Some(thought);
            complete.cumulative.cached_write_tokens = Some(cached_write);
            service
                .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(complete))
                .unwrap();
        }

        let partial_stream = stream(
            &service,
            &session,
            session.agent_id.as_str(),
            ProviderProfileId::new(),
            "coverage-model-partial",
        );
        let partial_execution = execution(&service, &session, &partial_stream, 11);
        service
            .apply_telemetry_event(dispatched_event(partial_execution.clone()))
            .unwrap();
        let mut partial = observation(partial_execution, 1, 300, 0, 0, 0);
        partial.cumulative = AgentUsageTokenValues {
            input_tokens: Some(300),
            ..AgentUsageTokenValues::default()
        };
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(partial))
            .unwrap();

        let statistics = service
            .query_statistics_at(fixed_request(AgentUsageRange::Today), dispatched_at(12))
            .unwrap();
        assert_eq!(statistics.totals.requests, 3);
        assert_eq!(statistics.totals.input_tokens.value, Some(600));
        assert_eq!(
            statistics.totals.input_tokens.coverage,
            AgentUsageMetricCoverage::Complete
        );
        assert_eq!(statistics.totals.total_tokens.value, Some(450));
        assert_eq!(
            statistics.totals.total_tokens.coverage,
            AgentUsageMetricCoverage::Partial
        );
        assert_eq!(statistics.totals.cached_tokens.value, Some(150));
        assert_eq!(statistics.totals.thought_tokens.value, Some(30));
        assert_eq!(statistics.totals.cached_write_tokens.value, Some(60));
        assert_eq!(statistics.totals.cache_hit_rate.basis_points, Some(3_333));
        assert_eq!(statistics.totals.cache_hit_rate.eligible_requests, 2);
        assert_eq!(statistics.totals.cache_hit_rate.total_requests, 3);
        assert_eq!(
            statistics.totals.cache_hit_rate.coverage,
            AgentUsageMetricCoverage::Partial
        );
        assert_eq!(statistics.totals.coverage.complete_requests, 2);
        assert_eq!(statistics.totals.coverage.partial_requests, 1);
    }

    #[test]
    fn per_request_totals_are_counted_while_their_breakdown_stays_a_floor() {
        let (_directory, service, session) = seeded_service();
        let stream = stream(
            &service,
            &session,
            session.agent_id.as_str(),
            ProviderProfileId::new(),
            "request-scoped-model",
        );
        let execution = execution(&service, &session, &stream, 9);
        service
            .apply_telemetry_event(dispatched_event(execution.clone()))
            .unwrap();

        // Three API requests inside the turn, each reporting its own total.
        for (index, request_total) in [40_000_u64, 60_000, 80_000].into_iter().enumerate() {
            let mut sample = observation(execution.clone(), index as u64 + 1, 0, 0, 0, 0);
            sample.source = AgentUsageObservationSource::RequestSample;
            sample.counter_scope = AgentUsageCounterScope::Request;
            sample.cumulative = AgentUsageTokenValues {
                total_tokens: Some(request_total),
                ..AgentUsageTokenValues::default()
            };
            service
                .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(sample))
                .unwrap();
        }

        // The turn-level reading breaks down that last request alone.
        let mut turn_end = observation(execution, 4, 5_000, 1_000, 74_000, 80_000);
        turn_end.counter_scope = AgentUsageCounterScope::Request;
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(turn_end))
            .unwrap();

        let statistics = service
            .query_statistics_at(fixed_request(AgentUsageRange::Today), dispatched_at(12))
            .unwrap();
        assert_eq!(statistics.totals.requests, 1);
        assert_eq!(statistics.totals.api_requests, Some(3));
        assert_eq!(statistics.totals.api_requests_reported_turns, 1);
        assert!(statistics.totals.api_requests_are_complete());
        assert_eq!(statistics.totals.total_tokens.value, Some(180_000));
        assert_eq!(statistics.totals.input_tokens.value, Some(5_000));
        assert_eq!(
            statistics.totals.input_tokens.coverage,
            AgentUsageMetricCoverage::Partial
        );
        assert_eq!(
            statistics.totals.cached_tokens.coverage,
            AgentUsageMetricCoverage::Partial
        );
        assert_eq!(
            statistics.totals.cache_hit_rate.coverage,
            AgentUsageMetricCoverage::Partial
        );
    }

    #[test]
    fn turn_scoped_per_request_totals_keep_the_turn_reading_for_the_breakdown() {
        // deepseek-harness-acp emits one `usage_update` per API request, each
        // carrying that request's own total, and the prompt result repeats the
        // turn's sum of the same per-request readings.
        let (_directory, service, session) = seeded_service();
        let stream = stream(
            &service,
            &session,
            session.agent_id.as_str(),
            ProviderProfileId::new(),
            "harness-model",
        );
        let execution = execution(&service, &session, &stream, 9);
        service
            .apply_telemetry_event(dispatched_event(execution.clone()))
            .unwrap();

        for (index, request_total) in [40_000_u64, 60_000, 80_000].into_iter().enumerate() {
            let mut sample = observation(execution.clone(), index as u64 + 1, 0, 0, 0, 0);
            sample.source = AgentUsageObservationSource::RequestSample;
            sample.counter_scope = AgentUsageCounterScope::Turn;
            sample.cumulative = AgentUsageTokenValues {
                total_tokens: Some(request_total),
                ..AgentUsageTokenValues::default()
            };
            service
                .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(sample))
                .unwrap();
        }

        // The prompt result restates the whole turn, so its breakdown covers
        // every request rather than the last one.
        let mut turn_end = observation(execution, 4, 60_000, 6_000, 114_000, 180_000);
        turn_end.counter_scope = AgentUsageCounterScope::Turn;
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(turn_end))
            .unwrap();

        let statistics = service
            .query_statistics_at(fixed_request(AgentUsageRange::Today), dispatched_at(12))
            .unwrap();
        assert_eq!(statistics.totals.requests, 1);
        assert_eq!(statistics.totals.api_requests, Some(3));
        assert!(statistics.totals.api_requests_are_complete());
        assert_eq!(statistics.totals.total_tokens.value, Some(180_000));
        assert_eq!(statistics.totals.input_tokens.value, Some(60_000));
        assert_eq!(statistics.totals.output_tokens.value, Some(6_000));
        assert_eq!(statistics.totals.cached_tokens.value, Some(114_000));
        // A turn-scoped reading covers the whole turn, so the per-request
        // breakdown is not a floor under it.
        assert_eq!(
            statistics.totals.input_tokens.coverage,
            AgentUsageMetricCoverage::Complete
        );
    }

    #[test]
    fn per_request_coverage_travels_with_the_api_request_sum() {
        let (_directory, service, session) = seeded_service();
        let stream = stream(
            &service,
            &session,
            session.agent_id.as_str(),
            ProviderProfileId::new(),
            "mixed-model",
        );

        // One turn from an adapter that reports each API request's own total.
        let sampled = execution(&service, &session, &stream, 9);
        service
            .apply_telemetry_event(dispatched_event(sampled.clone()))
            .unwrap();
        for (index, request_total) in [40_000_u64, 60_000].into_iter().enumerate() {
            let mut sample = observation(sampled.clone(), index as u64 + 1, 0, 0, 0, 0);
            sample.source = AgentUsageObservationSource::RequestSample;
            sample.counter_scope = AgentUsageCounterScope::Request;
            sample.cumulative = AgentUsageTokenValues {
                total_tokens: Some(request_total),
                ..AgentUsageTokenValues::default()
            };
            service
                .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(sample))
                .unwrap();
        }

        // A second turn from an adapter with no per-request signal at all.
        let unsampled = execution(&service, &session, &stream, 10);
        service
            .apply_telemetry_event(dispatched_event(unsampled.clone()))
            .unwrap();
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(observation(
                unsampled, 3, 500, 100, 0, 600,
            )))
            .unwrap();

        let statistics = service
            .query_statistics_at(fixed_request(AgentUsageRange::Today), dispatched_at(12))
            .unwrap();
        assert_eq!(statistics.totals.requests, 2);
        assert_eq!(statistics.totals.api_requests, Some(2));
        assert_eq!(statistics.totals.api_requests_reported_turns, 1);
        assert!(!statistics.totals.api_requests_are_complete());
    }

    #[test]
    fn agent_usage_service_recovers_from_poisoned_token_usage_cache_mutex() {
        let (_directory, service, session) = seeded_service();
        let stream = stream(
            &service,
            &session,
            session.agent_id.as_str(),
            ProviderProfileId::new(),
            "poison-test-model",
        );
        let exec = execution(&service, &session, &stream, 1);
        service
            .apply_telemetry_event(dispatched_event(exec.clone()))
            .unwrap();
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(observation(
                exec.clone(),
                1,
                100,
                50,
                0,
                150,
            )))
            .unwrap();

        let _ = std::thread::spawn({
            let cache = Arc::clone(&service.token_usage_cache);
            move || {
                let _guard = cache.lock().unwrap();
                panic!("intentional token_usage_cache poison");
            }
        })
        .join();
        assert!(service.token_usage_cache.is_poisoned());

        let first = service
            .latest_token_usage(&session.id, Some(&stream.binding_id))
            .expect("latest_token_usage must recover from poisoned cache mutex")
            .expect("usage fact should be present");
        assert_eq!(first.total_tokens, Some(150));

        // Subsequent observation invalidates the recovered cache entry cleanly.
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(observation(
                exec, 2, 200, 100, 0, 300,
            )))
            .unwrap();
        let second = service
            .latest_token_usage(&session.id, Some(&stream.binding_id))
            .expect("latest_token_usage should refresh after invalidation")
            .expect("updated usage fact should be present");
        assert_eq!(second.total_tokens, Some(300));
    }

    #[test]
    fn historical_codex_inclusive_rows_avoid_cache_double_count_without_regressing_claude() {
        let (directory, service, _seed) = seeded_service();

        // 1. Historical v0.2.0 Codex single-request row (exact #141 numbers:
        //    126,900 inclusive input, 126,321 cached, 1,000 output, 400 thought, 127,900 total).
        let codex_session = insert_session(&directory, &service, "codex-hist", "codex");
        let codex_stream = stream(
            &service,
            &codex_session,
            "codex",
            ProviderProfileId::new(),
            "gpt-5.4",
        );
        let single_exec = execution(&service, &codex_session, &codex_stream, 9);
        service
            .apply_telemetry_event(dispatched_event(single_exec.clone()))
            .unwrap();
        let mut single_obs = observation(single_exec, 1, 126_900, 1_000, 126_321, 127_900);
        single_obs.counter_scope = AgentUsageCounterScope::Request;
        single_obs.cumulative.thought_tokens = Some(400);
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(single_obs))
            .unwrap();

        let restored = service
            .latest_token_usage(&codex_session.id, Some(&codex_stream.binding_id))
            .unwrap()
            .expect("restored Codex snapshot");
        assert_eq!(restored.input_tokens, Some(579));
        assert_eq!(restored.cached_read_tokens, Some(126_321));
        assert_eq!(restored.total_tokens, Some(127_900));

        let codex_single_stats = service
            .query_statistics_at(
                AgentUsageStatisticsRequest {
                    session_ids: vec![codex_session.id.clone()],
                    ..fixed_request(AgentUsageRange::Today)
                },
                dispatched_at(12),
            )
            .unwrap();
        assert_eq!(codex_single_stats.totals.input_tokens.value, Some(579));
        assert_eq!(codex_single_stats.totals.cached_tokens.value, Some(126_321));
        assert_eq!(
            codex_single_stats.totals.cache_hit_rate.denominator_tokens,
            126_900
        );
        assert_eq!(
            codex_single_stats.totals.cache_hit_rate.basis_points,
            Some(9_954)
        );

        // 2. Historical v0.2.0 multi-request Codex row where delta.total_tokens
        //    is the sum of 3 requests (307,900) while cumulative_after.total_tokens
        //    is the final request's own total (127,900).
        let multi_session = insert_session(&directory, &service, "codex-multi", "codex");
        let multi_stream = stream(
            &service,
            &multi_session,
            "codex",
            ProviderProfileId::new(),
            "gpt-5.4",
        );
        let multi_exec = execution(&service, &multi_session, &multi_stream, 10);
        service
            .apply_telemetry_event(dispatched_event(multi_exec.clone()))
            .unwrap();
        for (idx, req_total) in [80_000_u64, 100_000, 127_900].into_iter().enumerate() {
            let mut sample = observation(multi_exec.clone(), idx as u64 + 1, 0, 0, 0, 0);
            sample.source = AgentUsageObservationSource::RequestSample;
            sample.counter_scope = AgentUsageCounterScope::Request;
            sample.cumulative = AgentUsageTokenValues {
                total_tokens: Some(req_total),
                ..AgentUsageTokenValues::default()
            };
            service
                .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(sample))
                .unwrap();
        }
        let mut multi_end = observation(multi_exec, 4, 126_900, 1_000, 126_321, 127_900);
        multi_end.counter_scope = AgentUsageCounterScope::Request;
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(multi_end))
            .unwrap();

        let multi_stats = service
            .query_statistics_at(
                AgentUsageStatisticsRequest {
                    session_ids: vec![multi_session.id.clone()],
                    ..fixed_request(AgentUsageRange::Today)
                },
                dispatched_at(12),
            )
            .unwrap();
        assert_eq!(multi_stats.totals.total_tokens.value, Some(307_900));
        assert_eq!(multi_stats.totals.input_tokens.value, Some(579));
        assert_eq!(multi_stats.totals.cached_tokens.value, Some(126_321));
        assert_eq!(multi_stats.totals.cache_hit_rate.basis_points, Some(9_954));

        // 3. Already-normalized low-cache Codex row (from Layer A) is idempotent.
        let norm_session = insert_session(&directory, &service, "codex-norm", "codex");
        let norm_stream = stream(
            &service,
            &norm_session,
            "codex",
            ProviderProfileId::new(),
            "gpt-5.4",
        );
        let norm_exec = execution(&service, &norm_session, &norm_stream, 11);
        service
            .apply_telemetry_event(dispatched_event(norm_exec.clone()))
            .unwrap();
        let mut norm_obs = observation(norm_exec, 1, 8_000, 1_000, 2_000, 11_000);
        norm_obs.counter_scope = AgentUsageCounterScope::Request;
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(norm_obs))
            .unwrap();

        let norm_stats = service
            .query_statistics_at(
                AgentUsageStatisticsRequest {
                    session_ids: vec![norm_session.id.clone()],
                    ..fixed_request(AgentUsageRange::Today)
                },
                dispatched_at(12),
            )
            .unwrap();
        assert_eq!(norm_stats.totals.input_tokens.value, Some(8_000));
        assert_eq!(norm_stats.totals.cached_tokens.value, Some(2_000));
        assert_eq!(norm_stats.totals.cache_hit_rate.basis_points, Some(2_000));

        // 4. Anthropic / Claude exclusive row remains completely untouched.
        let claude_session = insert_session(&directory, &service, "claude-excl", "claude");
        let claude_stream = stream(
            &service,
            &claude_session,
            "claude",
            ProviderProfileId::new(),
            "claude-sonnet-4-6",
        );
        let claude_exec = execution(&service, &claude_session, &claude_stream, 11);
        service
            .apply_telemetry_event(dispatched_event(claude_exec.clone()))
            .unwrap();
        let mut claude_obs = observation(claude_exec, 1, 600, 90, 1_400, 2_370);
        claude_obs.counter_scope = AgentUsageCounterScope::Turn;
        claude_obs.cumulative.cached_write_tokens = Some(250);
        claude_obs.cumulative.thought_tokens = Some(30);
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(claude_obs))
            .unwrap();

        let claude_stats = service
            .query_statistics_at(
                AgentUsageStatisticsRequest {
                    session_ids: vec![claude_session.id.clone()],
                    ..fixed_request(AgentUsageRange::Today)
                },
                dispatched_at(12),
            )
            .unwrap();
        assert_eq!(claude_stats.totals.input_tokens.value, Some(600));
        assert_eq!(claude_stats.totals.cached_tokens.value, Some(1_400));
        assert_eq!(claude_stats.totals.cache_hit_rate.denominator_tokens, 2_000);
        assert_eq!(claude_stats.totals.cache_hit_rate.basis_points, Some(7_000));
    }

    #[test]
    fn session_turn_token_usage_returns_per_turn_deltas_and_invalidates_cache() {
        let (_directory, service, session) = seeded_service();
        let stream = stream(
            &service,
            &session,
            session.agent_id.as_str(),
            ProviderProfileId::new(),
            "test-model",
        );
        let turn_1 = execution(&service, &session, &stream, 9);
        service
            .apply_telemetry_event(dispatched_event(turn_1.clone()))
            .unwrap();
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(observation(
                turn_1.clone(),
                1,
                1_000,
                300,
                4_000,
                5_300,
            )))
            .unwrap();

        let first_read = service.session_turn_token_usage(&session.id).unwrap();
        assert_eq!(first_read.len(), 1);
        assert_eq!(first_read[0].usage_execution_id, turn_1.usage_execution_id);
        assert_eq!(first_read[0].input_tokens, Some(1_000));
        assert_eq!(first_read[0].output_tokens, Some(300));
        assert_eq!(first_read[0].cached_read_tokens, Some(4_000));
        assert_eq!(first_read[0].total_tokens, Some(5_300));

        // Recording a second turn invalidates the cached list.
        let turn_2 = execution(&service, &session, &stream, 10);
        service
            .apply_telemetry_event(dispatched_event(turn_2.clone()))
            .unwrap();
        service
            .apply_telemetry_event(AgentUsageTelemetryEvent::Observation(observation(
                turn_2.clone(),
                2,
                1_600,
                700,
                8_000,
                10_300,
            )))
            .unwrap();

        let second_read = service.session_turn_token_usage(&session.id).unwrap();
        assert_eq!(second_read.len(), 2);
        assert_eq!(second_read[1].usage_execution_id, turn_2.usage_execution_id);
        assert_eq!(second_read[1].input_tokens, Some(600));
        assert_eq!(second_read[1].output_tokens, Some(400));
        assert_eq!(second_read[1].cached_read_tokens, Some(4_000));
        assert_eq!(second_read[1].total_tokens, Some(5_000));
    }
}
