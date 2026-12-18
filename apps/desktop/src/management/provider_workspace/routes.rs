//! Authoritative gateway route trail tracking and paginated request history
//! loading for the Config Center.
//!
//! All Routing tab rendering (live GPU route stage, walk narrative, and request
//! ledger table) has moved to `crates/vibex-management-ui/src/providers/`.
//! This module retains only the non-UI runtime state helpers owned by
//! [`ManagementCenter`].

use super::*;

/// How many requests the map remembers having watched.
const TRAIL_LIMIT: usize = 32;
/// How long a finished request's trail is kept after its end was heard.
const TRAIL_KEEP_MS: i64 = 60_000;

/// One member the gateway announced for a request.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GatewayTrailHop {
    pub profile_id: vibex_core::ModelProviderProfileId,
    /// The Key the member starts on.
    pub credential_id: Option<vibex_core::RequestId>,
    /// The member's place in the attempt order, from one.
    pub attempt: u32,
    /// When this window heard it, on the wall clock.
    pub heard_ms: i64,
}

/// A request the map watched while it ran: the members the gateway announced,
/// in order, each timed by when this window heard it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GatewayRouteTrail {
    pub request_id: vibex_core::RequestId,
    pub agent_id: Option<String>,
    pub model_route_id: Option<String>,
    pub requested_model: String,
    pub hops: Vec<GatewayTrailHop>,
    /// When its first token was heard.
    pub streaming_since: Option<i64>,
    /// When its end was heard, and how it ended.
    pub ended: Option<(i64, vibex_core::GatewayRequestOutcome)>,
}

impl GatewayRouteTrail {
    /// A request already running when the window started listening: all that
    /// is known is the member it is on now.
    fn from_inflight(inflight: &vibex_core::GatewayInflight) -> Self {
        Self {
            request_id: inflight.request_id.clone(),
            agent_id: inflight.agent_id.clone(),
            model_route_id: inflight.model_route_id.clone(),
            requested_model: inflight.requested_model.clone(),
            hops: vec![GatewayTrailHop {
                profile_id: inflight.model_provider_profile_id.clone(),
                credential_id: inflight.credential_id.clone(),
                attempt: inflight.attempt,
                heard_ms: inflight.started_at_ms,
            }],
            streaming_since: inflight.first_token_at_ms,
            ended: None,
        }
    }
}

/// Folds one gateway event into the trails, and forgets the ones whose flight
/// is long over.
fn note_trail(trails: &mut Vec<GatewayRouteTrail>, event: &vibex_core::GatewayEvent, now: i64) {
    match event {
        vibex_core::GatewayEvent::Began(inflight) => {
            let index = match trails
                .iter()
                .position(|trail| trail.request_id == inflight.request_id)
            {
                Some(index) => index,
                None => {
                    trails.push(GatewayRouteTrail {
                        hops: Vec::new(),
                        streaming_since: None,
                        ..GatewayRouteTrail::from_inflight(inflight)
                    });
                    trails.len() - 1
                }
            };
            let trail = &mut trails[index];
            // A member announced again is not a new step of the walk.
            if trail
                .hops
                .last()
                .is_none_or(|hop| hop.attempt != inflight.attempt)
            {
                trail.hops.push(GatewayTrailHop {
                    profile_id: inflight.model_provider_profile_id.clone(),
                    credential_id: inflight.credential_id.clone(),
                    attempt: inflight.attempt,
                    heard_ms: now,
                });
                // A new member has said nothing yet.
                trail.streaming_since = None;
            }
        }
        vibex_core::GatewayEvent::FirstToken { request_id, .. } => {
            if let Some(trail) = trails
                .iter_mut()
                .find(|trail| &trail.request_id == request_id)
            {
                trail.streaming_since.get_or_insert(now);
            }
        }
        vibex_core::GatewayEvent::Ended {
            request_id,
            outcome,
        } => {
            if let Some(trail) = trails
                .iter_mut()
                .find(|trail| &trail.request_id == request_id)
            {
                trail.ended.get_or_insert((now, *outcome));
            }
        }
        _ => return,
    }
    trails.retain(|trail| trail.ended.is_none_or(|(at, _)| now - at < TRAIL_KEEP_MS));
    while trails.len() > TRAIL_LIMIT {
        let oldest = trails
            .iter()
            .position(|trail| trail.ended.is_some())
            .unwrap_or(0);
        trails.remove(oldest);
    }
}

impl ManagementCenter {
    /// The ledger query for the range currently shown by the Routing tab.
    pub(crate) fn current_gateway_request_query(
        &self,
        before: Option<vibex_core::GatewayRequestCursor>,
    ) -> vibex_core::GatewayRequestQuery {
        let mut query = match self.gateway_request_range {
            GatewayRequestRange::Live => vibex_core::GatewayRequestQuery::default(),
            GatewayRequestRange::Day(day) => gateway_local_day_bounds(day)
                .map(|(start, end)| vibex_core::GatewayRequestQuery::in_window(start, end))
                .unwrap_or_default(),
        };
        if let Some(cursor) = before {
            query = query.after(cursor);
        }
        query
    }

    /// Replaces or extends the request list with one authority page.
    pub(crate) fn apply_gateway_request_page(
        &mut self,
        mut page: Vec<vibex_core::GatewayRequestSummary>,
        append: bool,
    ) {
        let has_more = page.len() >= vibex_core::GATEWAY_REQUEST_PAGE_LIMIT;
        if !append {
            self.gateway_requests.clear();
        }
        for request in page.drain(..) {
            if !self
                .gateway_requests
                .iter()
                .any(|known| known.request_id == request.request_id)
            {
                self.gateway_requests.push(request);
            }
        }
        self.gateway_requests.sort_by(|left, right| {
            right
                .created_at_ms
                .cmp(&left.created_at_ms)
                .then_with(|| left.request_id.as_str().cmp(right.request_id.as_str()))
        });
        self.gateway_requests_has_more = has_more;
    }

    pub(in crate::management) fn load_gateway_request_page(
        &mut self,
        append: bool,
        cx: &mut Context<Self>,
    ) {
        if append && (self.gateway_requests_loading || !self.gateway_requests_has_more) {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            self.gateway_requests_loading = false;
            cx.notify();
            return;
        };
        let before = append
            .then(|| {
                self.gateway_requests.last().map(|request| {
                    vibex_core::GatewayRequestCursor::new(
                        request.created_at_ms,
                        request.request_id.clone(),
                    )
                })
            })
            .flatten();
        if append && before.is_none() {
            self.gateway_requests_has_more = false;
            cx.notify();
            return;
        }
        let query = self.current_gateway_request_query(before);
        self.gateway_requests_generation = self.gateway_requests_generation.saturating_add(1);
        let generation = self.gateway_requests_generation;
        self.gateway_requests_loading = true;
        let this = cx.entity();
        self.gateway_request_load_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend.management().model_gateway_requests(query).await
            })
            .await;
            this.update(cx, |this, cx| {
                this.gateway_request_load_task = None;
                if generation != this.gateway_requests_generation {
                    return;
                }
                this.gateway_requests_loading = false;
                match outcome {
                    Ok(page) => this.apply_gateway_request_page(page, append),
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(in crate::management) fn set_gateway_request_range(
        &mut self,
        range: GatewayRequestRange,
        cx: &mut Context<Self>,
    ) {
        if self.gateway_request_range == range {
            return;
        }
        self.gateway_request_range = range;
        self.gateway_requests.clear();
        self.gateway_requests_has_more = false;
        self.gateway_route_pinned = None;
        self.load_gateway_request_page(false, cx);
    }

    /// Keeps the route map's memory of one gateway event.
    pub(crate) fn note_gateway_trail(&mut self, event: &vibex_core::GatewayEvent) {
        note_trail(
            &mut self.gateway_route_trails,
            event,
            vibex_core::unix_timestamp_ms(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_days_cover_today_and_the_previous_six_local_days() {
        use chrono::TimeZone as _;

        let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 2).unwrap();
        let days = gateway_request_days(today);
        assert_eq!(days.len(), 7);
        assert_eq!(days.first(), Some(&today));
        assert_eq!(
            days.last(),
            Some(&chrono::NaiveDate::from_ymd_opt(2026, 10, 27).unwrap())
        );

        let (start, end) = gateway_local_day_bounds(today).expect("a local day window");
        assert!(end > start);
        assert_eq!(
            chrono::Local
                .timestamp_millis_opt(start)
                .single()
                .expect("a local timestamp")
                .date_naive(),
            today
        );
    }

    fn profile_id(name: &str) -> vibex_core::ModelProviderProfileId {
        vibex_core::ModelProviderProfileId::parse(format!("model_provider_{name}"))
            .expect("a valid profile id")
    }

    fn request_id(name: &str) -> vibex_core::RequestId {
        vibex_core::RequestId::parse(format!("request_{name}")).expect("a valid request id")
    }

    fn provider_name(id: &vibex_core::ModelProviderProfileId) -> String {
        id.as_str()
            .strip_prefix("model_provider_")
            .unwrap_or(id.as_str())
            .to_string()
    }

    fn began(request: &str, provider: &str, attempt: u32) -> vibex_core::GatewayEvent {
        vibex_core::GatewayEvent::Began(vibex_core::GatewayInflight {
            request_id: request_id(request),
            agent_id: Some("codex".to_string()),
            model_route_id: Some("route-1".to_string()),
            requested_model: "group/route-1/gpt-5".to_string(),
            model_provider_profile_id: profile_id(provider),
            attempt,
            credential_id: None,
            wire_in: vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES.to_string(),
            wire_protocol_id: vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string(),
            started_at_ms: 0,
            first_token_at_ms: None,
        })
    }

    #[test]
    fn a_trail_follows_the_gateways_announcements() {
        let mut trails = Vec::new();
        note_trail(&mut trails, &began("request-1", "alpha", 1), 100);
        note_trail(&mut trails, &began("request-1", "alpha", 1), 150);
        note_trail(&mut trails, &began("request-1", "beta", 2), 400);
        note_trail(
            &mut trails,
            &vibex_core::GatewayEvent::FirstToken {
                request_id: request_id("request-1"),
                at_ms: 0,
            },
            900,
        );
        note_trail(
            &mut trails,
            &vibex_core::GatewayEvent::Ended {
                request_id: request_id("request-1"),
                outcome: vibex_core::GatewayRequestOutcome::Ok,
            },
            1_500,
        );
        assert_eq!(trails.len(), 1);
        let trail = &trails[0];
        assert_eq!(
            trail
                .hops
                .iter()
                .map(|hop| (provider_name(&hop.profile_id), hop.heard_ms))
                .collect::<Vec<_>>(),
            vec![("alpha".to_string(), 100), ("beta".to_string(), 400)]
        );
        assert_eq!(trail.streaming_since, Some(900));
        assert_eq!(
            trail.ended,
            Some((1_500, vibex_core::GatewayRequestOutcome::Ok))
        );

        // Once its flight is long over, the trail is forgotten.
        note_trail(
            &mut trails,
            &began("request-2", "alpha", 1),
            1_500 + TRAIL_KEEP_MS,
        );
        assert_eq!(trails.len(), 1);
        assert_eq!(trails[0].request_id, request_id("request-2"));
    }
}
