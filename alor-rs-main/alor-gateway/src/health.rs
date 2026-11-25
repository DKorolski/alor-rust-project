use std::collections::HashMap;
use std::time::Instant;

use serde::Serialize;

use alor_types::MarketState;

#[derive(Debug, Default, Clone, Serialize)]
pub struct GatewayV1Health {
    pub current_session_date: Option<chrono::NaiveDate>,
    pub terminal_status: Option<crate::gateway_v1::outcome::Status>,
    pub terminal_history:
        std::collections::BTreeMap<chrono::NaiveDate, crate::gateway_v1::outcome::Summary>,
    pub md_recovery_complete: bool,
    pub recovery_range_truncated: bool,
    pub missing_required_count: usize,
    pub missing_required_sample: Vec<i64>,
    pub audit_rows_total: u64,
    pub last_confirmed_label: Option<i64>,
    pub last_terminal_label: Option<i64>,
    pub terminal_published_total: u64,
    pub ordinary_delayed_total: u64,
    pub last_ordinary_delay_seconds: Option<i64>,
    pub last_terminal_error: Option<String>,
    pub publication_failed: bool,
    pub last_publication_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ControlPathStaleStatus {
    pub stale: bool,
    pub reason: Option<&'static str>,
    pub stale_for_ms: Option<u64>,
    pub last_rx_age_ms: Option<u64>,
    pub last_tx_age_ms: Option<u64>,
    pub last_control_success_age_ms: Option<u64>,
    pub last_control_failure_age_ms: Option<u64>,
    pub last_ping_pong_age_ms: Option<u64>,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct CwsFrameTraceEntry {
    pub ts_utc: i64,
    pub seq: u64,
    pub direction: String,
    pub conn_instance_id: Option<String>,
    pub opcode: Option<String>,
    pub guid: Option<String>,
    pub request_guid: Option<String>,
    pub correlation_guid: Option<String>,
    pub order_id: Option<String>,
    pub symbol: Option<String>,
    pub message_class: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
pub enum GatewayPhase {
    #[default]
    SyncingHistory,
    Reconnecting,
    SyncingGap,
    LiveReady,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
pub enum ResyncMode {
    #[default]
    Cold,
    Warm,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct HealthState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gateway_v1: Option<GatewayV1Health>,
    pub stack_name: Option<String>,
    pub gateway_instance_id: Option<String>,
    pub auth_principal_fingerprint: Option<String>,
    pub access_token_fingerprint: Option<String>,
    pub access_token_last_source: Option<String>,
    pub access_token_last_consumer: Option<String>,
    pub access_token_obtained_ts_utc: Option<i64>,
    pub access_token_last_used_ts_utc: Option<i64>,
    pub access_token_age_ms: Option<u64>,
    pub access_token_ttl_remaining_ms: Option<u64>,
    pub ws_connected: bool,
    pub cws_authorized: bool,
    pub cws_connection_instance_id: Option<String>,
    pub cws_connect_seq: u64,
    pub cws_reconnect_seq: u64,
    pub cws_connected_ts_utc: Option<i64>,
    pub cws_last_connect_ts_utc: Option<i64>,
    pub cws_last_transport_failure_ts_utc: Option<i64>,
    pub cws_last_rx_ts_utc: Option<i64>,
    pub cws_last_tx_ts_utc: Option<i64>,
    pub cws_last_limit_send_ts_utc: Option<i64>,
    pub cws_last_limit_error_ts_utc: Option<i64>,
    pub cws_last_successful_send_ts_utc: Option<i64>,
    pub cws_last_successful_ack_ts_utc: Option<i64>,
    pub cws_last_control_success_ts_utc: Option<i64>,
    pub cws_last_control_failure_ts_utc: Option<i64>,
    pub cws_last_authorize_ts_utc: Option<i64>,
    pub cws_last_ping_ts_utc: Option<i64>,
    pub cws_last_pong_ts_utc: Option<i64>,
    pub cws_pending_count: u64,
    pub cws_pending_guids: Vec<String>,
    pub cws_oldest_pending_age_ms: Option<u64>,
    pub request_map_size: u64,
    pub control_path_stale_after_sec: u64,
    pub control_path_stale_detected_total: u64,
    pub control_path_recycle_total: u64,
    pub control_path_recycle_success_total: u64,
    pub control_path_recycle_failed_total: u64,
    pub control_path_stale_blocked_send_total: u64,
    pub control_cws_mode: String,
    pub last_action_scope_mode: Option<String>,
    pub last_action_scope_open_ts_utc: Option<i64>,
    pub last_action_scope_authorize_ts_utc: Option<i64>,
    pub last_action_scope_send_ts_utc: Option<i64>,
    pub last_action_scope_close_ts_utc: Option<i64>,
    pub last_action_scope_error: Option<String>,
    pub last_action_scope_conn_instance_id: Option<String>,
    pub last_action_scope_primary_opcode: Option<String>,
    pub last_action_scope_followup_opcode: Option<String>,
    pub action_scope_open_total: u64,
    pub action_scope_open_failed_total: u64,
    pub action_scope_authorize_failed_total: u64,
    pub action_scope_send_total: u64,
    pub action_scope_send_failed_total: u64,
    pub action_scope_followup_total: u64,
    pub action_scope_followup_failed_total: u64,
    pub action_scope_close_total: u64,
    pub action_scope_close_failed_total: u64,
    pub post_recycle_exit_send_armed: bool,
    pub post_recycle_exit_send_used: bool,
    pub post_recycle_exit_send_window_ms: Option<u64>,
    pub post_recycle_exit_send_result: Option<String>,
    pub fresh_cws_authorized_after_recycle: bool,
    pub fresh_cws_conn_instance_id: Option<String>,
    pub fresh_cws_authorize_ts_utc: Option<i64>,
    pub stale_block_reason: Option<String>,
    pub post_recycle_exit_send_armed_total: u64,
    pub post_recycle_exit_send_attempt_total: u64,
    pub post_recycle_exit_send_success_total: u64,
    pub post_recycle_exit_send_failed_total: u64,
    pub post_recycle_exit_send_blocked_total: u64,
    pub last_bar_ts: i64,
    pub last_bar_age_sec: u64,
    pub last_positions_ts: i64,
    pub last_orders_ts: i64,
    pub reconnect_count: u64,
    pub token_refresh_count: u64,
    pub gateway_phase: GatewayPhase,
    pub readiness: bool,
    pub backpressure_lagged: bool,
    pub event_backpressure_lagged: bool,
    pub event_sink_degraded: bool,
    pub event_publish_retries_total: u64,
    pub event_publish_timeout_total: u64,
    pub event_publish_fail_total: u64,
    pub event_queue_full_drops_total: u64,
    pub last_event_publish_ts: i64,
    pub command_processed_total: u64,
    pub commands_received_total: u64,
    pub commands_accepted_total: u64,
    pub commands_rejected_total: u64,
    pub commands_duplicate_total: u64,
    pub command_duplicate_total: u64,
    pub command_expired_total: u64,
    pub command_validation_failed_total: u64,
    pub commands_rejected_http_code_total: HashMap<i64, u64>,
    pub cws_errors_total: u64,
    pub cws_reconnects_total: u64,
    pub cws_connect_total: u64,
    pub cws_reconnect_total: u64,
    pub cws_protocol_reset_total: u64,
    pub cws_limit_send_total: u64,
    pub cws_limit_error_total: u64,
    pub cws_pending_failed_total: u64,
    pub cws_create_limit_send_total: u64,
    pub cws_create_limit_success_total: u64,
    pub cws_create_limit_failure_total: u64,
    pub cws_delete_limit_send_total: u64,
    pub cws_delete_limit_success_total: u64,
    pub cws_delete_limit_failure_total: u64,
    pub cws_replace_limit_send_total: u64,
    pub cws_replace_limit_success_total: u64,
    pub cws_replace_limit_failure_total: u64,
    pub orders_ws_events_total: u64,
    pub orders_ws_status_total: HashMap<String, u64>,
    pub command_consumer_alive: bool,
    pub command_consumer_last_poll_ts_utc: i64,
    pub command_consumer_last_message_id: Option<String>,
    pub command_consumer_errors_total: u64,
    pub command_consumer_redis_timeouts_total: u64,
    pub ws_last_rx_ts: i64,
    pub ws_last_rx_age_sec: u64,
    pub ws_reconnects_total: u64,
    pub last_resync_mode: ResyncMode,
    pub last_gap_backfill_sec: u64,
    pub last_gap_backfill_bars: u64,
    pub active_subscriptions_count: u32,
    pub desired_subscriptions_count: u32,
    pub scheduler_state: Option<MarketState>,
    pub cws_recent_inbound_frames: Vec<CwsFrameTraceEntry>,
    pub cws_recent_outbound_frames: Vec<CwsFrameTraceEntry>,
    #[serde(skip)]
    pub cws_connected_at: Option<Instant>,
    #[serde(skip)]
    pub cws_last_rx_at: Option<Instant>,
    #[serde(skip)]
    pub cws_last_tx_at: Option<Instant>,
    #[serde(skip)]
    pub cws_last_control_success_at: Option<Instant>,
    #[serde(skip)]
    pub cws_last_control_failure_at: Option<Instant>,
    #[serde(skip)]
    pub cws_last_authorize_at: Option<Instant>,
    #[serde(skip)]
    pub cws_last_ping_at: Option<Instant>,
    #[serde(skip)]
    pub cws_last_pong_at: Option<Instant>,
    #[serde(skip)]
    pub cws_last_reconnect_at: Option<Instant>,
    #[serde(skip)]
    pub post_recycle_exit_send_armed_at: Option<Instant>,
    #[serde(skip)]
    pub post_recycle_exit_send_expected_conn_instance_id: Option<String>,
    #[serde(skip)]
    pub post_recycle_exit_send_request_id: Option<String>,
}

pub fn age_ms(value: Option<Instant>) -> Option<u64> {
    value.map(|instant| instant.elapsed().as_millis() as u64)
}

pub fn min_age_ms(first: Option<Instant>, second: Option<Instant>) -> Option<u64> {
    match (age_ms(first), age_ms(second)) {
        (Some(left), Some(right)) => Some(left.min(right)),
        (Some(left), None) => Some(left),
        (None, Some(right)) => Some(right),
        (None, None) => None,
    }
}

pub fn evaluate_control_path_stale(health: &HealthState) -> ControlPathStaleStatus {
    let threshold_ms = health.control_path_stale_after_sec.saturating_mul(1_000);
    let last_rx_age_ms = age_ms(health.cws_last_rx_at);
    let last_tx_age_ms = age_ms(health.cws_last_tx_at);
    let last_control_success_age_ms = age_ms(health.cws_last_control_success_at);
    let last_control_failure_age_ms = age_ms(health.cws_last_control_failure_at);
    let last_ping_pong_age_ms = min_age_ms(health.cws_last_ping_at, health.cws_last_pong_at);

    if threshold_ms == 0 {
        return ControlPathStaleStatus {
            stale: false,
            reason: None,
            stale_for_ms: None,
            last_rx_age_ms,
            last_tx_age_ms,
            last_control_success_age_ms,
            last_control_failure_age_ms,
            last_ping_pong_age_ms,
        };
    }

    let (reason, stale_for_ms) = match (last_control_success_age_ms, last_tx_age_ms) {
        (Some(age), _) if age > threshold_ms => (
            Some("cws_last_control_success_age_ms_exceeded"),
            Some(age - threshold_ms),
        ),
        (None, Some(age)) if age > threshold_ms => (
            Some("cws_last_control_success_missing_and_cws_last_tx_age_ms_exceeded"),
            Some(age - threshold_ms),
        ),
        (Some(_), Some(age)) if age > threshold_ms => (
            Some("cws_last_tx_age_ms_exceeded"),
            Some(age - threshold_ms),
        ),
        _ => (None, None),
    };

    ControlPathStaleStatus {
        stale: reason.is_some(),
        reason,
        stale_for_ms,
        last_rx_age_ms,
        last_tx_age_ms,
        last_control_success_age_ms,
        last_control_failure_age_ms,
        last_ping_pong_age_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn control_path_not_stale_when_recent_tx_exists() {
        let state = HealthState {
            control_path_stale_after_sec: 900,
            cws_last_tx_at: Some(Instant::now() - Duration::from_secs(30)),
            ..HealthState::default()
        };

        let stale = evaluate_control_path_stale(&state);
        assert!(!stale.stale);
        assert_eq!(stale.reason, None);
    }

    #[test]
    fn control_path_stale_when_no_control_success_and_tx_is_old() {
        let state = HealthState {
            control_path_stale_after_sec: 900,
            cws_last_tx_at: Some(Instant::now() - Duration::from_secs(901)),
            ..HealthState::default()
        };

        let stale = evaluate_control_path_stale(&state);
        assert!(stale.stale);
        assert_eq!(
            stale.reason,
            Some("cws_last_control_success_missing_and_cws_last_tx_age_ms_exceeded")
        );
        assert!(stale.stale_for_ms.unwrap_or_default() > 0);
    }

    #[test]
    fn control_path_stale_when_control_success_is_old() {
        let state = HealthState {
            control_path_stale_after_sec: 900,
            cws_last_tx_at: Some(Instant::now() - Duration::from_secs(10)),
            cws_last_control_success_at: Some(Instant::now() - Duration::from_secs(901)),
            ..HealthState::default()
        };

        let stale = evaluate_control_path_stale(&state);
        assert!(stale.stale);
        assert_eq!(
            stale.reason,
            Some("cws_last_control_success_age_ms_exceeded")
        );
    }
}
