#include "sc/steam_content.h"

#include <stddef.h>
#include <stdint.h>

_Static_assert(sizeof(sc_status) == 4, "sc_status must remain a 32-bit value");
_Static_assert(sizeof(sc_engine_handle) == 8, "engine handles must remain 64-bit");
_Static_assert(sizeof(sc_session_handle) == 8, "session handles must remain 64-bit");
_Static_assert(sizeof(sc_task_handle) == 8, "task handles must remain 64-bit");
_Static_assert(sizeof(sc_stream_handle) == 8, "stream handles must remain 64-bit");
_Static_assert(sizeof(sc_manifest_list_handle) == 8, "manifest-list handles must remain 64-bit");
_Static_assert(sizeof(sc_player_profiles_handle) == 8, "player-profile handles must remain 64-bit");
_Static_assert(SC_SESSION_FAILURE_PROTOCOL_ADAPTER == 8,
               "session protocol-adapter failure ordinal changed");
_Static_assert(SC_SESSION_FAILURE_RATE_LIMITED == 9,
               "session rate-limited failure ordinal changed or is missing");


_Static_assert(sizeof(sc_version) == 8, "sc_version layout changed");
_Static_assert(offsetof(sc_version, major) == 0, "sc_version.major offset changed");
_Static_assert(offsetof(sc_version, minor) == 2, "sc_version.minor offset changed");
_Static_assert(offsetof(sc_version, patch) == 4, "sc_version.patch offset changed");
_Static_assert(offsetof(sc_version, reserved) == 6, "sc_version.reserved offset changed");

_Static_assert(sizeof(sc_engine_options) == 4, "sc_engine_options layout changed");
_Static_assert(offsetof(sc_engine_options, event_capacity) == 0,
               "sc_engine_options.event_capacity offset changed");

_Static_assert(sizeof(sc_event) == 24, "sc_event layout changed");
_Static_assert(offsetof(sc_event, kind) == 0, "sc_event.kind offset changed");
_Static_assert(offsetof(sc_event, id) == 8, "sc_event.id offset changed");
_Static_assert(offsetof(sc_event, value) == 16, "sc_event.value offset changed");

_Static_assert(sizeof(sc_engine_info) == 48, "sc_engine_info layout changed");
_Static_assert(offsetof(sc_engine_info, struct_size) == 0, "sc_engine_info.struct_size offset changed");
_Static_assert(offsetof(sc_engine_info, abi_major) == 4, "sc_engine_info.abi_major offset changed");
_Static_assert(offsetof(sc_engine_info, abi_minor) == 8, "sc_engine_info.abi_minor offset changed");
_Static_assert(offsetof(sc_engine_info, engine_state) == 12, "sc_engine_info.engine_state offset changed");
_Static_assert(offsetof(sc_engine_info, features) == 16, "sc_engine_info.features offset changed");
_Static_assert(offsetof(sc_engine_info, capabilities) == 24,
               "sc_engine_info.capabilities offset changed");
_Static_assert(offsetof(sc_engine_info, reserved0) == 32, "sc_engine_info.reserved0 offset changed");
_Static_assert(offsetof(sc_engine_info, reserved1) == 40, "sc_engine_info.reserved1 offset changed");

_Static_assert(sizeof(sc_session_capabilities) == 24, "sc_session_capabilities layout changed");
_Static_assert(offsetof(sc_session_capabilities, available) == 8,
               "sc_session_capabilities.available offset changed");
_Static_assert(offsetof(sc_session_capabilities, known) == 16,
               "sc_session_capabilities.known offset changed");

_Static_assert(sizeof(sc_session_state) == 16, "sc_session_state layout changed");
_Static_assert(offsetof(sc_session_state, state) == 4, "sc_session_state.state offset changed");

_Static_assert(sizeof(sc_session_event) == 24, "sc_session_event layout changed");
_Static_assert(offsetof(sc_session_event, kind) == 4, "sc_session_event.kind offset changed");
_Static_assert(offsetof(sc_session_event, value) == 8, "sc_session_event.value offset changed");

_Static_assert(sizeof(sc_session_challenge) == 24, "sc_session_challenge layout changed");
_Static_assert(offsetof(sc_session_challenge, kind) == 4, "sc_session_challenge.kind offset changed");
_Static_assert(offsetof(sc_session_challenge, id_length) == 8,
               "sc_session_challenge.id_length offset changed");
_Static_assert(offsetof(sc_session_challenge, uri_length) == 16,
               "sc_session_challenge.uri_length offset changed");

_Static_assert(sizeof(sc_session_maintenance_result) == 32, "sc_session_maintenance_result layout changed");
_Static_assert(offsetof(sc_session_maintenance_result, step) == 4, "sc_session_maintenance_result.step offset changed");
_Static_assert(offsetof(sc_session_maintenance_result, replayable_requests) == 8,
               "sc_session_maintenance_result.replayable_requests offset changed");
_Static_assert(offsetof(sc_session_maintenance_result, abandoned_requests) == 16,
               "sc_session_maintenance_result.abandoned_requests offset changed");
_Static_assert(offsetof(sc_session_maintenance_result, service_result) == 24,
               "sc_session_maintenance_result.service_result offset changed");
_Static_assert(offsetof(sc_session_maintenance_result, service_result_present) == 28,
               "sc_session_maintenance_result.service_result_present offset changed");

_Static_assert(sizeof(sc_session_pump_result) == 16, "sc_session_pump_result layout changed");
_Static_assert(offsetof(sc_session_pump_result, outcome) == 4, "sc_session_pump_result.outcome offset changed");
_Static_assert(offsetof(sc_session_pump_result, messages) == 8, "sc_session_pump_result.messages offset changed");

_Static_assert(sizeof(sc_session_reconnect_result) == 32, "sc_session_reconnect_result layout changed");
_Static_assert(offsetof(sc_session_reconnect_result, replayable_requests) == 8,
               "sc_session_reconnect_result.replayable_requests offset changed");
_Static_assert(offsetof(sc_session_reconnect_result, abandoned_requests) == 16,
               "sc_session_reconnect_result.abandoned_requests offset changed");
_Static_assert(offsetof(sc_session_reconnect_result, failure_ordinal) == 24,
               "sc_session_reconnect_result.failure_ordinal offset changed");

_Static_assert(sizeof(sc_engine_settings) == 176, "sc_engine_settings layout changed");
_Static_assert(offsetof(sc_engine_settings, event_capacity) == 4,
               "sc_engine_settings.event_capacity offset changed");
_Static_assert(offsetof(sc_engine_settings, trust_roots_pem) == 8,
               "sc_engine_settings.trust_roots_pem offset changed");
_Static_assert(offsetof(sc_engine_settings, trust_roots_length) == 16,
               "sc_engine_settings.trust_roots_length offset changed");
_Static_assert(offsetof(sc_engine_settings, session_mode) == 24,
               "sc_engine_settings.session_mode offset changed");
_Static_assert(offsetof(sc_engine_settings, transport) == 28,
               "sc_engine_settings.transport offset changed");
_Static_assert(offsetof(sc_engine_settings, handshake_timeout_ms) == 52,
               "sc_engine_settings.handshake_timeout_ms offset changed");
_Static_assert(offsetof(sc_engine_settings, cm_candidates) == 64,
               "sc_engine_settings.cm_candidates offset changed");
_Static_assert(offsetof(sc_engine_settings, cm_candidates_length) == 72,
               "sc_engine_settings.cm_candidates_length offset changed");
_Static_assert(offsetof(sc_engine_settings, storage_root) == 80,
               "sc_engine_settings.storage_root offset changed");
_Static_assert(offsetof(sc_engine_settings, storage_root_length) == 88,
               "sc_engine_settings.storage_root_length offset changed");
_Static_assert(offsetof(sc_engine_settings, cdn_proxy) == 96,
               "sc_engine_settings.cdn_proxy offset changed");
_Static_assert(offsetof(sc_engine_settings, cdn_proxy_length) == 104,
               "sc_engine_settings.cdn_proxy_length offset changed");
_Static_assert(offsetof(sc_engine_settings, cm_proxy) == 112,
               "sc_engine_settings.cm_proxy offset changed");
_Static_assert(offsetof(sc_engine_settings, cm_proxy_length) == 120,
               "sc_engine_settings.cm_proxy_length offset changed");
_Static_assert(offsetof(sc_engine_settings, cm_proxy_authorization) == 128,
               "sc_engine_settings.cm_proxy_authorization offset changed");
_Static_assert(offsetof(sc_engine_settings, cm_proxy_authorization_length) == 136,
               "sc_engine_settings.cm_proxy_authorization_length offset changed");
_Static_assert(offsetof(sc_engine_settings, cm_proxy) == 112,
               "sc_engine_settings.cm_proxy offset changed");
_Static_assert(offsetof(sc_engine_settings, cm_proxy_length) == 120,
               "sc_engine_settings.cm_proxy_length offset changed");
_Static_assert(offsetof(sc_engine_settings, cm_proxy_authorization) == 128,
               "sc_engine_settings.cm_proxy_authorization offset changed");
_Static_assert(offsetof(sc_engine_settings, cm_proxy_authorization_length) == 136,
               "sc_engine_settings.cm_proxy_authorization_length offset changed");
_Static_assert(offsetof(sc_engine_settings, device_seed) == 144,
               "sc_engine_settings.device_seed offset changed");
_Static_assert(offsetof(sc_engine_settings, device_seed_length) == 152,
               "sc_engine_settings.device_seed_length offset changed");
_Static_assert(offsetof(sc_engine_settings, cdn_proxy_authorization) == 160,
               "sc_engine_settings.cdn_proxy_authorization offset changed");
_Static_assert(offsetof(sc_engine_settings, cdn_proxy_authorization_length) == 168,
               "sc_engine_settings.cdn_proxy_authorization_length offset changed");

_Static_assert(sizeof(sc_workshop_interaction_request) == 32,
               "sc_workshop_interaction_request layout changed");
_Static_assert(offsetof(sc_workshop_interaction_request, item_id) == 8,
               "sc_workshop_interaction_request.item_id offset changed");
_Static_assert(offsetof(sc_workshop_interaction_request, enabled) == 24,
               "sc_workshop_interaction_request.enabled offset changed");
_Static_assert(sizeof(sc_workshop_interaction_state) == 32,
               "sc_workshop_interaction_state layout changed");
_Static_assert(offsetof(sc_workshop_interaction_state, source) == 28,
               "sc_workshop_interaction_state.source offset changed");

_Static_assert(sizeof(sc_workshop_field) == 16, "sc_workshop_field layout changed");
_Static_assert(offsetof(sc_workshop_field, source) == 4, "sc_workshop_field.source offset changed");
_Static_assert(offsetof(sc_workshop_field, detail) == 8, "sc_workshop_field.detail offset changed");

_Static_assert(sizeof(sc_workshop_field_value) == 40, "sc_workshop_field_value layout changed");
_Static_assert(offsetof(sc_workshop_field_value, state) == 8,
               "sc_workshop_field_value.state offset changed");
_Static_assert(offsetof(sc_workshop_field_value, source) == 12,
               "sc_workshop_field_value.source offset changed");
_Static_assert(offsetof(sc_workshop_field_value, detail) == 16,
               "sc_workshop_field_value.detail offset changed");
_Static_assert(offsetof(sc_workshop_field_value, value) == 24,
               "sc_workshop_field_value.value offset changed");
_Static_assert(offsetof(sc_workshop_field_value, length) == 32,
               "sc_workshop_field_value.length offset changed");

_Static_assert(sizeof(sc_player_field_value) == 40, "sc_player_field_value layout changed");
_Static_assert(offsetof(sc_player_field_value, state) == 8,
               "sc_player_field_value.state offset changed");
_Static_assert(offsetof(sc_player_field_value, source) == 12,
               "sc_player_field_value.source offset changed");
_Static_assert(offsetof(sc_player_field_value, detail) == 16,
               "sc_player_field_value.detail offset changed");
_Static_assert(offsetof(sc_player_field_value, value) == 24,
               "sc_player_field_value.value offset changed");
_Static_assert(offsetof(sc_player_field_value, length) == 32,
               "sc_player_field_value.length offset changed");

_Static_assert(sizeof(sc_player_playtime_row) == 32, "sc_player_playtime_row layout changed");
_Static_assert(offsetof(sc_player_playtime_row, app_id) == 8,
               "sc_player_playtime_row.app_id offset changed");
_Static_assert(offsetof(sc_player_playtime_row, present) == 12,
               "sc_player_playtime_row.present offset changed");
_Static_assert(offsetof(sc_player_playtime_row, playtime_forever_minutes) == 16,
               "sc_player_playtime_row.playtime_forever_minutes offset changed");
_Static_assert(offsetof(sc_player_playtime_row, playtime_2weeks_minutes) == 20,
               "sc_player_playtime_row.playtime_2weeks_minutes offset changed");
_Static_assert(offsetof(sc_player_playtime_row, last_played_unix_seconds) == 24,
               "sc_player_playtime_row.last_played_unix_seconds offset changed");

_Static_assert(sizeof(sc_workshop_capability_report) == 40, "sc_workshop_capabilities layout changed");
_Static_assert(offsetof(sc_workshop_capability_report, provider) == 8,
               "sc_workshop_capabilities.provider offset changed");
_Static_assert(offsetof(sc_workshop_capability_report, abi) == 16,
               "sc_workshop_capabilities.abi offset changed");
_Static_assert(offsetof(sc_workshop_capability_report, known) == 24,
               "sc_workshop_capabilities.known offset changed");

_Static_assert(sizeof(sc_manifest_files_request) == 32, "sc_manifest_files_request layout changed");
_Static_assert(offsetof(sc_manifest_files_request, app_id) == 8,
               "sc_manifest_files_request.app_id offset changed");
_Static_assert(offsetof(sc_manifest_files_request, depot_id) == 16,
               "sc_manifest_files_request.depot_id offset changed");
_Static_assert(offsetof(sc_manifest_files_request, manifest_id) == 24,
               "sc_manifest_files_request.manifest_id offset changed");

_Static_assert(sizeof(sc_manifest_file_row) == 32, "sc_manifest_file_row layout changed");
_Static_assert(offsetof(sc_manifest_file_row, state) == 8, "sc_manifest_file_row.state offset changed");
_Static_assert(offsetof(sc_manifest_file_row, flags) == 12, "sc_manifest_file_row.flags offset changed");
_Static_assert(offsetof(sc_manifest_file_row, size) == 16, "sc_manifest_file_row.size offset changed");
_Static_assert(offsetof(sc_manifest_file_row, chunk_count) == 24,
               "sc_manifest_file_row.chunk_count offset changed");

_Static_assert(sizeof(sc_workshop_search_tag) == 24, "sc_workshop_search_tag layout changed");
_Static_assert(offsetof(sc_workshop_search_tag, value) == 8,
               "sc_workshop_search_tag.value offset changed");
_Static_assert(offsetof(sc_workshop_search_tag, value_length) == 16,
               "sc_workshop_search_tag.value_length offset changed");

_Static_assert(sizeof(sc_workshop_search_request) == 96, "sc_workshop_search_request layout changed");
_Static_assert(offsetof(sc_workshop_search_request, tag_groups) == 80,
               "sc_workshop_search_request.tag_groups offset changed");
_Static_assert(sizeof(sc_workshop_tag_group) == 24, "sc_workshop_tag_group layout changed");
_Static_assert(offsetof(sc_workshop_search_request, created_after) == 4,
               "sc_workshop_search_request.created_after offset changed");
_Static_assert(offsetof(sc_workshop_search_request, app_id) == 8,
               "sc_workshop_search_request.app_id offset changed");
_Static_assert(offsetof(sc_workshop_search_request, sort) == 12,
               "sc_workshop_search_request.sort offset changed");
_Static_assert(offsetof(sc_workshop_search_request, trend_window) == 16,
               "sc_workshop_search_request.trend_window offset changed");
_Static_assert(offsetof(sc_workshop_search_request, page_size) == 20,
               "sc_workshop_search_request.page_size offset changed");
_Static_assert(offsetof(sc_workshop_search_request, page_offset) == 24,
               "sc_workshop_search_request.page_offset offset changed");
_Static_assert(offsetof(sc_workshop_search_request, content_types) == 32,
               "sc_workshop_search_request.content_types offset changed");
_Static_assert(offsetof(sc_workshop_search_request, content_type_count) == 40,
               "sc_workshop_search_request.content_type_count offset changed");
_Static_assert(offsetof(sc_workshop_search_request, query_text) == 48,
               "sc_workshop_search_request.query_text offset changed");
_Static_assert(offsetof(sc_workshop_search_request, query_text_length) == 56,
               "sc_workshop_search_request.query_text_length offset changed");
_Static_assert(offsetof(sc_workshop_search_request, tags) == 64,
               "sc_workshop_search_request.tags offset changed");
_Static_assert(offsetof(sc_workshop_search_request, tag_count) == 72,
               "sc_workshop_search_request.tag_count offset changed");

_Static_assert(sizeof(sc_workshop_search_page) == 24, "sc_workshop_search_page layout changed");
_Static_assert(offsetof(sc_workshop_search_page, next_offset) == 8,
               "sc_workshop_search_page.next_offset offset changed");
_Static_assert(offsetof(sc_workshop_search_page, total) == 12,
               "sc_workshop_search_page.total offset changed");
_Static_assert(offsetof(sc_workshop_search_page, source) == 16,
               "sc_workshop_search_page.source offset changed");

_Static_assert(sizeof(sc_workshop_author_request) == 40, "sc_workshop_author_request layout changed");
_Static_assert(offsetof(sc_workshop_author_request, author_id) == 8,
               "sc_workshop_author_request.author_id offset changed");
_Static_assert(offsetof(sc_workshop_author_request, page_size) == 16,
               "sc_workshop_author_request.page_size offset changed");
_Static_assert(offsetof(sc_workshop_author_request, page_offset) == 20,
               "sc_workshop_author_request.page_offset offset changed");
_Static_assert(offsetof(sc_workshop_author_request, content_types) == 24,
               "sc_workshop_author_request.content_types offset changed");
_Static_assert(offsetof(sc_workshop_author_request, content_type_count) == 32,
               "sc_workshop_author_request.content_type_count offset changed");

_Static_assert(sizeof(sc_workshop_personal_request) == 40, "sc_workshop_personal_request layout changed");
_Static_assert(offsetof(sc_workshop_personal_request, sort) == 32, "personal sort tail offset");
_Static_assert(SC_WORKSHOP_PERSONAL_SORT_DEFAULT == 0 && SC_WORKSHOP_PERSONAL_SORT_CREATED_DESC == 4, "personal sort ordinals");
_Static_assert(offsetof(sc_workshop_personal_request, account_id) == 8,
               "sc_workshop_personal_request.account_id offset changed");
_Static_assert(offsetof(sc_workshop_personal_request, list) == 16,
               "sc_workshop_personal_request.list offset changed");
_Static_assert(offsetof(sc_workshop_personal_request, page_size) == 20,
               "sc_workshop_personal_request.page_size offset changed");
_Static_assert(offsetof(sc_workshop_personal_request, page_offset) == 24,
               "sc_workshop_personal_request.page_offset offset changed");

_Static_assert(sizeof(sc_workshop_comments_request) == 32, "sc_workshop_comments_request layout changed");
_Static_assert(offsetof(sc_workshop_comments_request, item_id) == 8,
               "sc_workshop_comments_request.item_id offset changed");
_Static_assert(offsetof(sc_workshop_comments_request, sort) == 16,
               "sc_workshop_comments_request.sort offset changed");
_Static_assert(offsetof(sc_workshop_comments_request, page_size) == 20,
               "sc_workshop_comments_request.page_size offset changed");
_Static_assert(offsetof(sc_workshop_comments_request, page_offset) == 24,
               "sc_workshop_comments_request.page_offset offset changed");

/* The comment ordinals cross the C boundary, so the header and the Rust contract have to agree on them. */
_Static_assert(SC_WORKSHOP_COMMENT_SORT_OLDEST_FIRST == 1 && SC_WORKSHOP_COMMENT_SORT_NEWEST_FIRST == 2,
               "comment sort ordinals changed");
_Static_assert(SC_WORKSHOP_COMMENT_ID == 1 && SC_WORKSHOP_COMMENT_ITEM == 2 &&
                   SC_WORKSHOP_COMMENT_AUTHOR == 3 && SC_WORKSHOP_COMMENT_BODY == 4 &&
                   SC_WORKSHOP_COMMENT_CREATED_AT == 5 && SC_WORKSHOP_COMMENT_UPDATED_AT == 6,
               "comment field ordinals changed");

/* The resolution stage ordinal space mirrors the core's `ContentResolutionStage`, one-based and contiguous from
   NOT_AUTHENTICATED, with RESOLVED as the zero outside that run. The order is part of the contract, so it is
   pinned here one number at a time: a reordering or a gap has to be a deliberate change to this assertion. */
_Static_assert(SC_WORKSHOP_RESOLVE_STAGE_RESOLVED == 0,
               "the resolved stage must stay zero so an unwritten response claims nothing");
_Static_assert(SC_WORKSHOP_RESOLVE_STAGE_NOT_AUTHENTICATED == 1,
               "resolution stage ordinals changed");
_Static_assert(SC_WORKSHOP_RESOLVE_STAGE_PRODUCT_INFO == 2, "resolution stage ordinals changed");
_Static_assert(SC_WORKSHOP_RESOLVE_STAGE_MANIFEST_REQUEST_CODE == 3,
               "resolution stage ordinals changed");
_Static_assert(SC_WORKSHOP_RESOLVE_STAGE_CONTENT_SERVERS == 4, "resolution stage ordinals changed");
_Static_assert(SC_WORKSHOP_RESOLVE_STAGE_DEPOT_KEY == 5, "resolution stage ordinals changed");
_Static_assert(SC_WORKSHOP_RESOLVE_STAGE_MANIFEST_FETCH == 6, "resolution stage ordinals changed");
_Static_assert(SC_WORKSHOP_RESOLVE_STAGE_MANIFEST_DECODE == 7, "resolution stage ordinals changed");
_Static_assert(SC_WORKSHOP_RESOLVE_STAGE_WORKSHOP_DETAILS == 8, "resolution stage ordinals changed");
_Static_assert(SC_WORKSHOP_RESOLVE_STAGE_SESSION_UNAVAILABLE == 9,
               "resolution stage ordinals changed");
_Static_assert(SC_WORKSHOP_RESOLVE_STAGE_WORKSHOP_DEPOT == 10, "resolution stage ordinals changed");
_Static_assert(SC_WORKSHOP_RESOLVE_STAGE_MANIFEST_IDENTITY == 11,
               "resolution stage ordinals changed");
_Static_assert(SC_WORKSHOP_RESOLVE_STAGE_CLOSED == 12, "resolution stage ordinals changed");
_Static_assert(SC_WORKSHOP_RESOLVE_STAGE_SESSION_GENERATION_LOST == 13,
               "resolution stage ordinals changed");

_Static_assert(SC_TASK_FAILURE_SESSION_GENERATION_LOST == 11,
               "task failure ordinals changed");
_Static_assert(SC_TASK_FAILURE_CONTENT_DIRECTORY_UNAVAILABLE == 12,
               "task failure ordinals changed");
_Static_assert(SC_TASK_FAILURE_MANIFEST_TRANSPORT_UNAVAILABLE == 13,
               "task failure ordinals changed");

/* The identity rows are three numbers in the order the response carries them. */
_Static_assert(SC_WORKSHOP_IDENTITY_APP == 1 && SC_WORKSHOP_IDENTITY_DEPOT == 2 &&
                   SC_WORKSHOP_IDENTITY_MANIFEST == 3,
               "identity row ordinals changed");

/* The resolution operation is the eighth bit of the same append-only operation space. */
_Static_assert(SC_WORKSHOP_RESOLVE == (1u << 7), "workshop resolve operation bit changed");

_Static_assert(sizeof(sc_workshop_details_result) == 32,
               "sc_workshop_details_result layout changed");
_Static_assert(offsetof(sc_workshop_details_result, item_id) == 8,
               "sc_workshop_details_result.item_id offset changed");
_Static_assert(offsetof(sc_workshop_details_result, result) == 16,
               "sc_workshop_details_result.result offset changed");
_Static_assert(offsetof(sc_workshop_details_result, service_result) == 24,
               "sc_workshop_details_result.service_result offset changed");
_Static_assert(SC_WORKSHOP_DETAILS_OK == 0 && SC_WORKSHOP_DETAILS_INTERNAL == 6,
               "workshop details status ordinals changed");

_Static_assert(sizeof(sc_workshop_resolve_request) == 24, "sc_workshop_resolve_request layout changed");
_Static_assert(offsetof(sc_workshop_resolve_request, app_id) == 4,
               "sc_workshop_resolve_request.app_id offset changed");
_Static_assert(offsetof(sc_workshop_resolve_request, item_id) == 8,
               "sc_workshop_resolve_request.item_id offset changed");
_Static_assert(offsetof(sc_workshop_resolve_request, content_manifest_id) == 16,
               "sc_workshop_resolve_request.content_manifest_id offset changed");

_Static_assert(sizeof(sc_workshop_resolve_response) == 96,
               "sc_workshop_resolve_response layout changed");
_Static_assert(offsetof(sc_workshop_resolve_response, item_id) == 8,
               "sc_workshop_resolve_response.item_id offset changed");
_Static_assert(offsetof(sc_workshop_resolve_response, app_id) == 16,
               "sc_workshop_resolve_response.app_id offset changed");
_Static_assert(offsetof(sc_workshop_resolve_response, depot_id) == 24,
               "sc_workshop_resolve_response.depot_id offset changed");
_Static_assert(offsetof(sc_workshop_resolve_response, manifest_id) == 32,
               "sc_workshop_resolve_response.manifest_id offset changed");
_Static_assert(offsetof(sc_workshop_resolve_response, app) == 40,
               "sc_workshop_resolve_response.app offset changed");
_Static_assert(offsetof(sc_workshop_resolve_response, depot) == 56,
               "sc_workshop_resolve_response.depot offset changed");
_Static_assert(offsetof(sc_workshop_resolve_response, manifest) == 72,
               "sc_workshop_resolve_response.manifest offset changed");
_Static_assert(offsetof(sc_workshop_resolve_response, stage) == 88,
               "sc_workshop_resolve_response.stage offset changed");
_Static_assert(offsetof(sc_workshop_resolve_response, source) == 92,
               "sc_workshop_resolve_response.source offset changed");

_Static_assert(sizeof(sc_stream_request) == 64, "sc_stream_request layout changed");
_Static_assert(offsetof(sc_stream_request, app_id) == 8, "sc_stream_request.app_id offset changed");
_Static_assert(offsetof(sc_stream_request, file_path) == 32,
               "sc_stream_request.file_path offset changed");
_Static_assert(offsetof(sc_stream_request, cache_capacity_bytes) == 48,
               "sc_stream_request.cache_capacity_bytes offset changed");
_Static_assert(offsetof(sc_stream_request, retry_limit) == 56,
               "sc_stream_request.retry_limit offset changed");
_Static_assert(sizeof(sc_stream_demand) == 48, "sc_stream_demand layout changed");
_Static_assert(offsetof(sc_stream_demand, position) == 8, "sc_stream_demand.position offset changed");
_Static_assert(offsetof(sc_stream_demand, rebuffered) == 40,
               "sc_stream_demand.rebuffered offset changed");
_Static_assert(sizeof(sc_stream_buffer_snapshot) == 64,
               "sc_stream_buffer_snapshot append-only layout changed");
_Static_assert(offsetof(sc_stream_buffer_snapshot, position) == 8,
               "sc_stream_buffer_snapshot.position offset changed");
_Static_assert(offsetof(sc_stream_buffer_snapshot, cached_bytes) == 48,
               "sc_stream_buffer_snapshot.cached_bytes offset changed");
_Static_assert(offsetof(sc_stream_buffer_snapshot, contiguous_cached_bytes) == 56,
               "sc_stream_buffer_snapshot.contiguous_cached_bytes must append");
_Static_assert(sizeof(sc_stream_telemetry) == 176, "sc_stream_telemetry append-only layout changed");
_Static_assert(offsetof(sc_stream_telemetry, cache_evictions) == 104,
               "sc_stream_telemetry original prefix changed");
_Static_assert(offsetof(sc_stream_telemetry, foreground_fetch_started) == 112,
               "sc_stream_telemetry foreground counters must append");
_Static_assert(offsetof(sc_stream_telemetry, cancelled_requests) == 152,
               "sc_stream_telemetry cancellation counters must append");
_Static_assert(offsetof(sc_stream_telemetry, foreground_reused) == 168,
               "sc_stream_telemetry reuse counter must append");
_Static_assert(sizeof(sc_stream_read_result) == 32, "sc_stream_read_result layout changed");
_Static_assert(offsetof(sc_stream_read_result, failure) == 4,
               "sc_stream_read_result.failure offset changed");
_Static_assert(offsetof(sc_stream_read_result, written) == 8,
               "sc_stream_read_result.written offset changed");
_Static_assert(offsetof(sc_stream_read_result, generation) == 16,
               "sc_stream_read_result.generation offset changed");
_Static_assert(offsetof(sc_stream_read_result, cdn_provider) == 24,
               "sc_stream_read_result.cdn_provider offset changed");
_Static_assert(SC_STREAM_FAILURE_CLOSED == 1 && SC_STREAM_FAILURE_INTERNAL == 10,
               "stream failure ordinals changed");
_Static_assert(SC_CDN_PROVIDER_UNKNOWN == 0 && SC_CDN_PROVIDER_OTHER == 11,
               "CDN provider ordinals changed");

_Static_assert(sizeof(sc_download_request) == 48, "sc_download_request layout changed");
_Static_assert(offsetof(sc_download_request, chunk_concurrency) == 4,
               "sc_download_request.chunk_concurrency offset changed");
_Static_assert(offsetof(sc_download_request, app_id) == 8, "sc_download_request.app_id offset changed");
_Static_assert(offsetof(sc_download_request, depot_id) == 16,
               "sc_download_request.depot_id offset changed");
_Static_assert(offsetof(sc_download_request, manifest_id) == 24,
               "sc_download_request.manifest_id offset changed");
_Static_assert(offsetof(sc_download_request, destination) == 32,
               "sc_download_request.destination offset changed");
_Static_assert(offsetof(sc_download_request, destination_length) == 40,
               "sc_download_request.destination_length offset changed");

_Static_assert(sizeof(sc_task_status) == 96, "sc_task_status layout changed");
_Static_assert(offsetof(sc_task_status, state) == 4, "sc_task_status.state offset changed");
_Static_assert(offsetof(sc_task_status, network_bytes) == 8,
               "sc_task_status.network_bytes offset changed");
_Static_assert(offsetof(sc_task_status, committed_bytes) == 32,
               "sc_task_status.committed_bytes offset changed");
_Static_assert(offsetof(sc_task_status, total_decoded_bytes) == 56,
               "sc_task_status.total_decoded_bytes offset changed");
_Static_assert(offsetof(sc_task_status, error_ordinal) == 64,
               "sc_task_status.error_ordinal offset changed");
_Static_assert(offsetof(sc_task_status, revision) == 72,
               "sc_task_status.revision must append after the original prefix");
_Static_assert(offsetof(sc_task_status, network_bytes_per_second) == 80,
               "sc_task_status.network_bytes_per_second offset changed");
_Static_assert(offsetof(sc_task_status, first_content_received) == 88,
               "sc_task_status.first_content_received offset changed");

int main(void) { return 0; }
