#include "sc/steam_content.h"

#include <stddef.h>
#include <stdint.h>

_Static_assert(sizeof(sc_status) == 4, "sc_status must remain a 32-bit value");
_Static_assert(sizeof(sc_engine_handle) == 8, "engine handles must remain 64-bit");
_Static_assert(sizeof(sc_task_handle) == 8, "task handles must remain 64-bit");
_Static_assert(sizeof(sc_stream_handle) == 8, "stream handles must remain 64-bit");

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

_Static_assert(sizeof(sc_engine_settings) == 144, "sc_engine_settings layout changed");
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

_Static_assert(sizeof(sc_workshop_capability_report) == 40, "sc_workshop_capabilities layout changed");
_Static_assert(offsetof(sc_workshop_capability_report, provider) == 8,
               "sc_workshop_capabilities.provider offset changed");
_Static_assert(offsetof(sc_workshop_capability_report, abi) == 16,
               "sc_workshop_capabilities.abi offset changed");
_Static_assert(offsetof(sc_workshop_capability_report, known) == 24,
               "sc_workshop_capabilities.known offset changed");

_Static_assert(sizeof(sc_workshop_search_tag) == 24, "sc_workshop_search_tag layout changed");
_Static_assert(offsetof(sc_workshop_search_tag, value) == 8,
               "sc_workshop_search_tag.value offset changed");
_Static_assert(offsetof(sc_workshop_search_tag, value_length) == 16,
               "sc_workshop_search_tag.value_length offset changed");

_Static_assert(sizeof(sc_workshop_search_request) == 80, "sc_workshop_search_request layout changed");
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

_Static_assert(sizeof(sc_workshop_personal_request) == 32, "sc_workshop_personal_request layout changed");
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

_Static_assert(sizeof(sc_stream_request) == 64, "sc_stream_request layout changed");
_Static_assert(offsetof(sc_stream_request, app_id) == 8, "sc_stream_request.app_id offset changed");
_Static_assert(offsetof(sc_stream_request, file_path) == 32,
               "sc_stream_request.file_path offset changed");
_Static_assert(offsetof(sc_stream_request, cache_capacity_bytes) == 48,
               "sc_stream_request.cache_capacity_bytes offset changed");
_Static_assert(offsetof(sc_stream_request, retry_limit) == 56,
               "sc_stream_request.retry_limit offset changed");

_Static_assert(sizeof(sc_download_request) == 48, "sc_download_request layout changed");
_Static_assert(offsetof(sc_download_request, app_id) == 8, "sc_download_request.app_id offset changed");
_Static_assert(offsetof(sc_download_request, depot_id) == 16,
               "sc_download_request.depot_id offset changed");
_Static_assert(offsetof(sc_download_request, manifest_id) == 24,
               "sc_download_request.manifest_id offset changed");
_Static_assert(offsetof(sc_download_request, destination) == 32,
               "sc_download_request.destination offset changed");
_Static_assert(offsetof(sc_download_request, destination_length) == 40,
               "sc_download_request.destination_length offset changed");

_Static_assert(sizeof(sc_task_status) == 72, "sc_task_status layout changed");
_Static_assert(offsetof(sc_task_status, state) == 4, "sc_task_status.state offset changed");
_Static_assert(offsetof(sc_task_status, network_bytes) == 8,
               "sc_task_status.network_bytes offset changed");
_Static_assert(offsetof(sc_task_status, committed_bytes) == 32,
               "sc_task_status.committed_bytes offset changed");
_Static_assert(offsetof(sc_task_status, total_decoded_bytes) == 56,
               "sc_task_status.total_decoded_bytes offset changed");
_Static_assert(offsetof(sc_task_status, error_ordinal) == 64,
               "sc_task_status.error_ordinal offset changed");

int main(void) { return 0; }
