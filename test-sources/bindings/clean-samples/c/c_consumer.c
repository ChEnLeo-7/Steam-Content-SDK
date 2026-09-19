#include "sc/steam_content.h"

int main(void) {
  sc_version version = {0};
  sc_engine_options options = {8};
  sc_engine_handle engine = 0;
  sc_event event = {0};

  if (sc_abi_version(&version) != SC_STATUS_OK || version.major != 0) return 1;
  if (sc_engine_create(&options, &engine) != SC_STATUS_OK) return 2;
  if (sc_engine_start(engine) != SC_STATUS_OK) return 3;
  if (sc_event_poll(engine, &event, 0) != SC_STATUS_NO_EVENT) return 4;
  if (sc_engine_close(engine) != SC_STATUS_OK) return 5;
  if (sc_engine_release(engine) != SC_STATUS_OK) return 6;
  return 0;
}
