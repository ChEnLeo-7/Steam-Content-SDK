#include "sc/steam_content.h"

_Static_assert(SC_WORKSHOP_ITEM_FAVOURITED == 16, "old Workshop ordinals must not move");
_Static_assert(SC_WORKSHOP_ITEM_VIEWS == 17, "old Workshop ordinals must not move");
_Static_assert(SC_WORKSHOP_ITEM_CONTENT_MANIFEST == 18,
               "the content-manifest identity must use the appended ordinal");

int main(void) {
  sc_version version = {0};
  if (sc_abi_version(&version) != SC_STATUS_OK || version.major != 0) return 1;

  sc_engine_options options = {.event_capacity = 8};
  sc_engine_handle engine = 0;
  if (sc_engine_create(&options, &engine) != SC_STATUS_OK) return 2;
  if (sc_engine_start(engine) != SC_STATUS_OK) return 3;

  sc_task_handle task = 0;
  if (sc_task_create(engine, &task) != SC_STATUS_OK) return 4;
  sc_event event = {0};
  if (sc_event_poll(engine, &event, 0) != SC_STATUS_OK) return 5;
  if (event.kind != 1) return 6;

  const uint8_t bytes[] = "abcdef";
  sc_stream_handle stream = 0;
  if (sc_stream_preview_create(bytes, 6, &stream) != SC_STATUS_OK) return 7;
  uint8_t output[4] = {0};
  size_t written = 0;
  if (sc_stream_read(stream, 1, output, sizeof(output), &written) != SC_STATUS_OK) return 8;
  if (written != 4 || output[0] != 'b' || output[3] != 'e') return 9;
  if (sc_stream_read(stream, 6, output, sizeof(output), &written) != SC_STATUS_OK || written != 0) return 10;
  if (sc_stream_read(stream, 0, NULL, 0, &written) != SC_STATUS_OK || written != 0) return 11;
  if (sc_stream_close(stream) != SC_STATUS_OK) return 12;
  if (sc_stream_read(stream, 0, output, 1, &written) != SC_STATUS_CLOSED) return 13;
  if (sc_stream_release(stream) != SC_STATUS_OK) return 14;
  if (sc_stream_release(stream) != SC_STATUS_INVALID_HANDLE) return 15;

  if (sc_task_release(task) != SC_STATUS_OK) return 16;
  if (sc_engine_release(engine) != SC_STATUS_OK) return 17;
  return 0;
}
