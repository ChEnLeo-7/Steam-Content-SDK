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

int main(void) { return 0; }
