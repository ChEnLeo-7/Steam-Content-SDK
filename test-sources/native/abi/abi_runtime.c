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
  return 0;
}
