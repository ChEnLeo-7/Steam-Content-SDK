#include "sc/steam_content.h"

#include <stdint.h>
#include <string.h>

static int expect(int condition, int code) { return condition ? 0 : code; }

int main(void) {
  sc_version version = {0};
  if (sc_abi_version(&version) != SC_STATUS_OK) return 1;
  if (expect(version.major == SC_ABI_MAJOR && version.minor >= SC_ABI_MINOR, 2)) return 2;
  if (expect(version.reserved == 0, 3)) return 3;

  if (sc_engine_start(UINT64_C(0xfeed)) != SC_STATUS_INVALID_HANDLE) return 4;
  uint8_t error[64] = {0};
  size_t error_length = 0;
  if (sc_last_error_message(error, sizeof(error), &error_length) != SC_STATUS_OK) return 5;
  if (expect(error_length > 0 && error_length < sizeof(error), 6)) return 6;
  if (expect(memcmp(error, "invalid engine handle", error_length) == 0, 7)) return 7;

  size_t required = 0;
  if (sc_last_error_message(NULL, 0, &required) != SC_STATUS_INVALID_ARGUMENT) return 8;
  if (expect(required == error_length, 9)) return 9;
  if (sc_last_error_message(error, 1, &required) != SC_STATUS_INVALID_ARGUMENT) return 10;
  if (expect(required == error_length, 11)) return 11;

  sc_engine_handle engine = 0;
  if (sc_engine_create(NULL, &engine) != SC_STATUS_OK || engine == 0) return 12;
  if (sc_engine_release(engine) != SC_STATUS_OK) return 13;
  if (sc_engine_release(engine) != SC_STATUS_INVALID_HANDLE) return 14;

  /* Chunk content primitives: the checksum rule, the verify answer, and a stored decode. */
  const uint8_t chunk[] = "wallhub chunk fixture";
  const size_t chunk_length = sizeof(chunk) - 1;
  uint32_t checksum = 0;
  if (sc_chunk_checksum(chunk, chunk_length, &checksum) != SC_STATUS_OK) return 15;
  if (expect(checksum != 0, 16)) return 16;

  uint8_t matches = 0;
  if (sc_chunk_verify(chunk, chunk_length, checksum, &matches) != SC_STATUS_OK) return 17;
  if (expect(matches == 1, 18)) return 18;
  if (sc_chunk_verify(chunk, chunk_length, checksum ^ 1u, &matches) != SC_STATUS_OK) return 19;
  if (expect(matches == 0, 20)) return 20;

  uint8_t decoded[32] = {0};
  size_t written = 0;
  if (sc_chunk_decode(chunk, chunk_length, NULL, 0, checksum, (uint32_t)chunk_length, decoded,
                      sizeof(decoded), &written) != SC_STATUS_OK)
    return 21;
  if (expect(written == chunk_length && memcmp(decoded, chunk, chunk_length) == 0, 22)) return 22;

  /* A short buffer reports the required length and leaves the caller's bytes untouched. */
  uint8_t tiny[4] = {0xAA, 0xAA, 0xAA, 0xAA};
  written = 0;
  if (sc_chunk_decode(chunk, chunk_length, NULL, 0, checksum, (uint32_t)chunk_length, tiny,
                      sizeof(tiny), &written) != SC_STATUS_BUFFER_TOO_SMALL)
    return 23;
  if (expect(written == chunk_length, 24)) return 24;
  for (size_t index = 0; index < sizeof(tiny); ++index) {
    if (tiny[index] != 0xAA) return 25;
  }

  /* Frame v1 (ADR 0024): feature mask, capability mask, and struct-size validation. */
  uint64_t features = 0;
  if (sc_abi_features(&features) != SC_STATUS_OK) return 26;
  if (expect((features & SC_FEATURE_CHUNK_PRIMITIVES) != 0, 27)) return 27;
  if (expect((features & SC_FEATURE_CAPABILITY_QUERY) != 0, 28)) return 28;

  sc_engine_handle frame_engine = 0;
  if (sc_engine_create(NULL, &frame_engine) != SC_STATUS_OK) return 29;
  sc_engine_info info = {0};
  info.struct_size = (uint32_t)sizeof(info);
  if (sc_engine_get_info(frame_engine, &info) != SC_STATUS_OK) return 30;
  if (expect(info.abi_major == SC_ABI_MAJOR && info.abi_minor >= SC_ABI_MINOR, 31)) return 31;
  if (expect((info.capabilities & SC_CAPABILITY_TASK_HANDLES) != 0, 32)) return 32;
  /* A family bit must stay clear until the provider or plane behind it is installed, and this engine has
     none: no session-backed family may be claimed. */
  if (expect((info.capabilities &
              (SC_CAPABILITY_SESSION | SC_CAPABILITY_RESOLUTION | SC_CAPABILITY_DOWNLOAD_CONTROL |
               SC_CAPABILITY_RANGE_STREAM | SC_CAPABILITY_WORKSHOP | SC_CAPABILITY_PLAYER)) == 0,
             33))
    return 33;

  sc_engine_info small = {0};
  small.struct_size = 8;
  if (sc_engine_get_info(frame_engine, &small) != SC_STATUS_INVALID_STRUCT_SIZE) return 34;
  if (expect(small.abi_major == 0 && small.capabilities == 0, 35)) return 35;

  struct {
    sc_engine_info value;
    uint64_t tail[4];
  } extended = {0};
  extended.value.struct_size = (uint32_t)sizeof(extended);
  extended.tail[0] = UINT64_C(0x1122334455667788);
  if (sc_engine_get_info(frame_engine, &extended.value) != SC_STATUS_OK) return 36;
  if (expect(extended.tail[0] == UINT64_C(0x1122334455667788), 37)) return 37;
  uint64_t item_id = 7;
  sc_workshop_details_result detail_result = {0};
  detail_result.struct_size = (uint32_t)sizeof(detail_result);
  if (sc_workshop_details_many(frame_engine, &item_id, 0, &detail_result,
                               (uint32_t)sizeof(detail_result)) !=
      SC_STATUS_INVALID_ARGUMENT)
    return 138;
  if (sc_workshop_details_many(frame_engine, &item_id, 1, &detail_result,
                               (uint32_t)sizeof(detail_result)) != SC_STATUS_UNSUPPORTED)
    return 139;
  if (sc_workshop_details_many_in_app(frame_engine, &item_id, 1, 0, &detail_result,
                                      (uint32_t)sizeof(detail_result)) !=
      SC_STATUS_INVALID_ARGUMENT)
    return 140;
  if (sc_workshop_details_many_in_app(frame_engine, &item_id, 1, 431960, &detail_result,
                                      (uint32_t)sizeof(detail_result)) !=
      SC_STATUS_UNSUPPORTED)
    return 141;
  struct extended_workshop_detail_result {
    sc_workshop_details_result value;
    uint64_t tail;
  } extended_results[2] = {0};
  uint64_t two_item_ids[2] = {7, 8};
  for (size_t index = 0; index < 2; ++index) {
    extended_results[index].value.struct_size = (uint32_t)sizeof(extended_results[index]);
    extended_results[index].tail = UINT64_C(0x8877665544332211);
  }
  if (sc_workshop_details_many(frame_engine, two_item_ids, 2,
                               &extended_results[0].value,
                               (uint32_t)sizeof(extended_results[0])) != SC_STATUS_UNSUPPORTED)
    return 142;
  if (expect(extended_results[0].tail == UINT64_C(0x8877665544332211) &&
                 extended_results[1].tail == UINT64_C(0x8877665544332211),
             143))
    return 143;
  /* Vote reads never overwrite the caller's sentinel on failure, including absent session support. */
  uint32_t user_vote = UINT32_C(0xfeedbeef);
  if (sc_workshop_user_vote(frame_engine, 7, NULL) != SC_STATUS_INVALID_ARGUMENT) return 144;
  if (sc_workshop_user_vote(frame_engine, 0, &user_vote) != SC_STATUS_INVALID_ARGUMENT) return 145;
  if (sc_workshop_user_vote(UINT64_MAX, 7, &user_vote) != SC_STATUS_INVALID_HANDLE) return 146;
  if (sc_workshop_user_vote(frame_engine, UINT64_MAX, &user_vote) != SC_STATUS_UNSUPPORTED) return 147;
  if (user_vote != UINT32_C(0xfeedbeef)) return 148;
  if (sc_engine_close(frame_engine) != SC_STATUS_OK) return 149;
  if (sc_workshop_user_vote(frame_engine, 7, &user_vote) != SC_STATUS_CLOSED) return 150;
  if (user_vote != UINT32_C(0xfeedbeef)) return 151;
  if (sc_engine_release(frame_engine) != SC_STATUS_OK) return 38;
  if (sc_workshop_user_vote(frame_engine, 7, &user_vote) != SC_STATUS_INVALID_HANDLE) return 152;
  if (user_vote != UINT32_C(0xfeedbeef)) return 153;

  /* Session family: an engine without a session provider must say so instead of pretending. */
  sc_engine_handle session_engine = 0;
  if (sc_engine_create(NULL, &session_engine) != SC_STATUS_OK) return 39;
  sc_session_handle session = 0;
  if (sc_session_create(session_engine, &session) != SC_STATUS_UNSUPPORTED) return 40;
  if (sc_session_create(session_engine, NULL) != SC_STATUS_INVALID_ARGUMENT) return 41;
  sc_session_capabilities capabilities = {0};
  capabilities.struct_size = (uint32_t)sizeof(capabilities);
  if (sc_session_get_capabilities(UINT64_C(0xfeed), &capabilities) != SC_STATUS_INVALID_HANDLE) return 42;
  /* The struct is validated before the handle, so a malformed struct reports its own status. */
  sc_session_state session_state = {0};
  session_state.struct_size = (uint32_t)sizeof(session_state);
  if (sc_session_get_state(UINT64_C(0xfeed), &session_state) != SC_STATUS_INVALID_HANDLE) return 43;
  session_state.struct_size = 4;
  if (sc_session_get_state(UINT64_C(0xfeed), &session_state) != SC_STATUS_INVALID_STRUCT_SIZE) return 46;
  /* The account id accessor validates its output before its handle, and an unknown handle writes nothing. */
  uint64_t account_id = UINT64_C(0);
  if (sc_session_account_id(UINT64_C(0xfeed), NULL) != SC_STATUS_INVALID_ARGUMENT) return 80;
  if (sc_session_account_id(UINT64_C(0xfeed), &account_id) != SC_STATUS_INVALID_HANDLE) return 81;
  if (account_id != UINT64_C(0)) return 82;
  if (sc_session_release(UINT64_C(0xfeed)) != SC_STATUS_INVALID_HANDLE) return 44;
  if (sc_engine_release(session_engine) != SC_STATUS_OK) return 45;

  /* Engine settings: a size below the minimum is rejected, session mode without trust roots is an
     argument error, and mode NONE builds an engine that advertises no session family. */
  sc_engine_settings settings = {0};
  settings.struct_size = 8;
  sc_engine_handle settings_engine = 0;
  if (sc_engine_create_with_settings(&settings, &settings_engine) != SC_STATUS_INVALID_STRUCT_SIZE)
    return 46;
  settings.struct_size = (uint32_t)sizeof(settings);
  settings.event_capacity = 8;
  settings.session_mode = SC_SESSION_MODE_ANONYMOUS;
  if (sc_engine_create_with_settings(&settings, &settings_engine) != SC_STATUS_INVALID_ARGUMENT)
    return 47;
  settings.session_mode = SC_SESSION_MODE_NONE;
  if (sc_engine_create_with_settings(&settings, &settings_engine) != SC_STATUS_OK) return 48;
  sc_engine_info settings_info = {0};
  settings_info.struct_size = (uint32_t)sizeof(settings_info);
  if (sc_engine_get_info(settings_engine, &settings_info) != SC_STATUS_OK) return 49;
  if (expect((settings_info.capabilities & SC_CAPABILITY_SESSION) == 0, 50)) return 50;
  if (sc_engine_release(settings_engine) != SC_STATUS_OK) return 51;

  /* A host route replaces discovery: a malformed candidate is a caller error, and the first-release size
     keeps working with the appended fields absent. */
  settings.struct_size = (uint32_t)sizeof(settings);
  settings.cm_candidates = (const uint8_t*)"cm.invalid:not-a-port";
  settings.cm_candidates_length = 22;
  if (sc_engine_create_with_settings(&settings, &settings_engine) != SC_STATUS_INVALID_ARGUMENT)
    return 52;
  settings.cm_candidates = NULL;
  settings.cm_candidates_length = 0;
  settings.struct_size = 64;
  if (sc_engine_create_with_settings(&settings, &settings_engine) != SC_STATUS_OK) return 53;
  if (sc_engine_release(settings_engine) != SC_STATUS_OK) return 54;

  /* Download control: an engine without a data plane reports unsupported, and the frame's struct and handle
     rules apply to the download family too. */
  sc_engine_handle data_engine = 0;
  if (sc_engine_create(NULL, &data_engine) != SC_STATUS_OK) return 55;
  sc_download_request download = {0};
  download.struct_size = (uint32_t)sizeof(download);
  download.app_id = 7;
  download.depot_id = 8;
  sc_task_handle download_task = 0;
  if (sc_download_start(data_engine, &download, &download_task) != SC_STATUS_UNSUPPORTED) return 56;
  download.struct_size = 4;
  if (sc_download_start(data_engine, &download, &download_task) != SC_STATUS_INVALID_STRUCT_SIZE)
    return 57;
  download.struct_size = (uint32_t)sizeof(download);
  download.app_id = 0;
  if (sc_download_start(data_engine, &download, &download_task) != SC_STATUS_INVALID_ARGUMENT)
    return 58;
  download.app_id = 7;
  /* An appended host destination is validated before the capability check: a null pointer for a non-zero
     length is a caller error even on an engine with no data plane. */
  download.destination = NULL;
  download.destination_length = 4;
  if (sc_download_start(data_engine, &download, &download_task) != SC_STATUS_INVALID_ARGUMENT)
    return 66;
  download.destination_length = 0;
  sc_task_status snapshot = {0};
  snapshot.struct_size = (uint32_t)sizeof(snapshot);
  if (sc_task_get_status(UINT64_C(0xfeed), &snapshot) != SC_STATUS_INVALID_HANDLE) return 59;
  snapshot.struct_size = 4;
  if (sc_task_get_status(UINT64_C(0xfeed), &snapshot) != SC_STATUS_INVALID_STRUCT_SIZE) return 60;
  sc_event task_event = {0};
  if (sc_task_poll_event(UINT64_C(0xfeed), &task_event, 0) != SC_STATUS_INVALID_HANDLE) return 61;
  /* Pause and resume follow the same handle rules as every other task control. */
  if (sc_task_pause(UINT64_C(0xfeed)) != SC_STATUS_INVALID_HANDLE) return 67;
  if (sc_task_resume(UINT64_C(0xfeed)) != SC_STATUS_INVALID_HANDLE) return 68;
  /* Range streaming: the request is validated before the capability check, and an engine with no data plane
     reports unsupported rather than handing out a handle nothing can serve. */
  sc_stream_request stream_request = {0};
  stream_request.struct_size = (uint32_t)sizeof(stream_request);
  stream_request.app_id = 7;
  stream_request.depot_id = 8;
  sc_stream_handle stream_handle = 0;
  if (sc_stream_open(data_engine, &stream_request, &stream_handle) != SC_STATUS_INVALID_ARGUMENT)
    return 69;
  stream_request.file_path = (const uint8_t*)"video/a.bin";
  stream_request.file_path_length = 11;
  if (sc_stream_open(data_engine, &stream_request, &stream_handle) != SC_STATUS_UNSUPPORTED)
    return 70;
  stream_request.struct_size = 8;
  if (sc_stream_open(data_engine, &stream_request, &stream_handle) != SC_STATUS_INVALID_STRUCT_SIZE)
    return 71;
  stream_request.struct_size = (uint32_t)sizeof(stream_request);
  if (sc_stream_read(UINT64_C(0xfeed), 0, NULL, 0, NULL) != SC_STATUS_INVALID_ARGUMENT) return 72;
  /* Manifest file listing is the range family's content-resolution companion: the same data plane gates it,
     and its reads follow the same handle and struct-size rules. */
  sc_manifest_files_request files_request = {0};
  files_request.struct_size = (uint32_t)sizeof(files_request);
  files_request.app_id = 7;
  files_request.depot_id = 8;
  sc_manifest_list_handle manifest_list = 0;
  if (sc_manifest_files_open(data_engine, &files_request, &manifest_list) != SC_STATUS_UNSUPPORTED)
    return 73;
  files_request.depot_id = 0;
  if (sc_manifest_files_open(data_engine, &files_request, &manifest_list) != SC_STATUS_INVALID_ARGUMENT)
    return 74;
  files_request.depot_id = 8;
  files_request.struct_size = 8;
  if (sc_manifest_files_open(data_engine, &files_request, &manifest_list) != SC_STATUS_INVALID_STRUCT_SIZE)
    return 75;
  if (sc_manifest_files_count(UINT64_C(0xfeed), NULL) != SC_STATUS_INVALID_ARGUMENT) return 76;
  if (sc_manifest_files_count(UINT64_C(0xfeed), &(uint32_t){0}) != SC_STATUS_INVALID_HANDLE) return 77;
  if (sc_manifest_file_path_copy(UINT64_C(0xfeed), 0, NULL, 0, NULL) != SC_STATUS_INVALID_ARGUMENT)
    return 78;
  if (sc_manifest_files_release(UINT64_C(0xfeed)) != SC_STATUS_INVALID_HANDLE) return 79;
  if (sc_engine_release(data_engine) != SC_STATUS_OK) return 62;

  /* A CM proxy is a host route input: an authorization without an endpoint is a caller error rather than a
     silently ignored credential, and a proxy endpoint with no session still builds an engine. */
  sc_engine_settings proxy_settings = {0};
  proxy_settings.struct_size = (uint32_t)sizeof(proxy_settings);
  proxy_settings.cm_proxy_authorization = (const uint8_t*)"Basic dXNlcjpwYXNz";
  proxy_settings.cm_proxy_authorization_length = 18;
  sc_engine_handle proxy_engine = 0;
  if (sc_engine_create_with_settings(&proxy_settings, &proxy_engine) != SC_STATUS_INVALID_ARGUMENT)
    return 63;
  proxy_settings.cm_proxy = (const uint8_t*)"127.0.0.1:8080";
  proxy_settings.cm_proxy_length = 14;
  if (sc_engine_create_with_settings(&proxy_settings, &proxy_engine) != SC_STATUS_OK) return 64;
  if (sc_engine_release(proxy_engine) != SC_STATUS_OK) return 65;
  return 0;
}
