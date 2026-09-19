#include <node_api.h>

#include <cstddef>
#include <cstdint>
#include <string>

#include "sc/steam_content.h"

namespace {

const char* status_name(sc_status status) {
  switch (status) {
    case SC_STATUS_OK:
      return "OK";
    case SC_STATUS_NO_EVENT:
      return "NO_EVENT";
    case SC_STATUS_INVALID_ARGUMENT:
      return "INVALID_ARGUMENT";
    case SC_STATUS_INVALID_HANDLE:
      return "INVALID_HANDLE";
    case SC_STATUS_CLOSED:
      return "CLOSED";
    case SC_STATUS_INTERNAL:
      return "INTERNAL";
    case SC_STATUS_PANIC:
      return "PANIC";
    case SC_STATUS_EVENT_OVERFLOW:
      return "EVENT_OVERFLOW";
    default:
      return "UNKNOWN";
  }
}

std::string last_error(sc_status status) {
  std::size_t length = 0;
  (void)sc_last_error_message(nullptr, 0, &length);
  if (length == 0) return std::string("sc-content-ffi returned ") + status_name(status);

  std::string message(length, '\0');
  std::size_t actual = 0;
  if (sc_last_error_message(reinterpret_cast<std::uint8_t*>(message.data()), message.size(),
                            &actual) != SC_STATUS_OK) {
    return std::string("sc-content-ffi returned ") + status_name(status);
  }
  message.resize(actual);
  return message;
}

napi_value undefined(napi_env env) {
  napi_value value;
  napi_get_undefined(env, &value);
  return value;
}

napi_value throw_status(napi_env env, sc_status status) {
  const std::string message = last_error(status);
  napi_value text;
  napi_value error;
  napi_value value;
  napi_create_string_utf8(env, message.c_str(), message.size(), &text);
  napi_create_error(env, nullptr, text, &error);
  napi_create_int32(env, status, &value);
  napi_set_named_property(env, error, "status", value);
  napi_create_string_utf8(env, status_name(status), NAPI_AUTO_LENGTH, &value);
  napi_set_named_property(env, error, "code", value);
  napi_throw(env, error);
  return nullptr;
}

bool get_args(napi_env env, napi_callback_info info, std::size_t expected, napi_value* args) {
  std::size_t count = expected;
  if (napi_get_cb_info(env, info, &count, args, nullptr, nullptr) != napi_ok || count != expected) {
    napi_throw_type_error(env, nullptr, "invalid native argument count");
    return false;
  }
  return true;
}

bool get_u32(napi_env env, napi_value value, std::uint32_t* output) {
  if (napi_get_value_uint32(env, value, output) != napi_ok) {
    napi_throw_type_error(env, nullptr, "expected an unsigned 32-bit integer");
    return false;
  }
  return true;
}

bool get_u64(napi_env env, napi_value value, std::uint64_t* output) {
  bool lossless = false;
  if (napi_get_value_bigint_uint64(env, value, output, &lossless) != napi_ok || !lossless) {
    napi_throw_type_error(env, nullptr, "expected a lossless unsigned bigint");
    return false;
  }
  return true;
}

napi_value make_u64(napi_env env, std::uint64_t value) {
  napi_value output;
  napi_create_bigint_uint64(env, value, &output);
  return output;
}

napi_value abi_version(napi_env env, napi_callback_info info) {
  napi_value args[1];
  if (!get_args(env, info, 0, args)) return nullptr;
  sc_version version{};
  const sc_status status = sc_abi_version(&version);
  if (status != SC_STATUS_OK) return throw_status(env, status);

  napi_value output;
  napi_value value;
  napi_create_object(env, &output);
  napi_create_uint32(env, version.major, &value);
  napi_set_named_property(env, output, "major", value);
  napi_create_uint32(env, version.minor, &value);
  napi_set_named_property(env, output, "minor", value);
  napi_create_uint32(env, version.patch, &value);
  napi_set_named_property(env, output, "patch", value);
  return output;
}

napi_value engine_create(napi_env env, napi_callback_info info) {
  napi_value args[1];
  if (!get_args(env, info, 1, args)) return nullptr;
  std::uint32_t capacity;
  if (!get_u32(env, args[0], &capacity)) return nullptr;
  const sc_engine_options options{capacity};
  sc_engine_handle engine = 0;
  const sc_status status = sc_engine_create(&options, &engine);
  return status == SC_STATUS_OK ? make_u64(env, engine) : throw_status(env, status);
}

template <sc_status (*Function)(std::uint64_t)>
napi_value handle_call(napi_env env, napi_callback_info info) {
  napi_value args[1];
  if (!get_args(env, info, 1, args)) return nullptr;
  std::uint64_t handle;
  if (!get_u64(env, args[0], &handle)) return nullptr;
  const sc_status status = Function(handle);
  return status == SC_STATUS_OK ? undefined(env) : throw_status(env, status);
}

napi_value engine_state(napi_env env, napi_callback_info info) {
  napi_value args[1];
  if (!get_args(env, info, 1, args)) return nullptr;
  std::uint64_t engine;
  if (!get_u64(env, args[0], &engine)) return nullptr;
  std::uint32_t state = 0;
  const sc_status status = sc_engine_state(engine, &state);
  if (status != SC_STATUS_OK) return throw_status(env, status);
  napi_value output;
  napi_create_uint32(env, state, &output);
  return output;
}

napi_value task_create(napi_env env, napi_callback_info info) {
  napi_value args[1];
  if (!get_args(env, info, 1, args)) return nullptr;
  std::uint64_t engine;
  if (!get_u64(env, args[0], &engine)) return nullptr;
  sc_task_handle task = 0;
  const sc_status status = sc_task_create(engine, &task);
  return status == SC_STATUS_OK ? make_u64(env, task) : throw_status(env, status);
}

napi_value event_poll(napi_env env, napi_callback_info info) {
  napi_value args[2];
  if (!get_args(env, info, 2, args)) return nullptr;
  std::uint64_t engine;
  std::uint32_t timeout;
  if (!get_u64(env, args[0], &engine) || !get_u32(env, args[1], &timeout)) return nullptr;
  sc_event event{};
  const sc_status status = sc_event_poll(engine, &event, timeout);
  if (status == SC_STATUS_NO_EVENT) {
    napi_value output;
    napi_get_null(env, &output);
    return output;
  }
  if (status != SC_STATUS_OK) return throw_status(env, status);

  napi_value output;
  napi_value value;
  napi_create_object(env, &output);
  napi_create_uint32(env, event.kind, &value);
  napi_set_named_property(env, output, "kind", value);
  napi_set_named_property(env, output, "id", make_u64(env, event.id));
  napi_set_named_property(env, output, "value", make_u64(env, event.value));
  return output;
}

napi_value stream_create(napi_env env, napi_callback_info info) {
  napi_value args[1];
  if (!get_args(env, info, 1, args)) return nullptr;
  bool is_buffer = false;
  napi_is_buffer(env, args[0], &is_buffer);
  if (!is_buffer) {
    napi_throw_type_error(env, nullptr, "preview stream data must be a Buffer");
    return nullptr;
  }
  void* data = nullptr;
  std::size_t length = 0;
  napi_get_buffer_info(env, args[0], &data, &length);
  sc_stream_handle stream = 0;
  const sc_status status =
      sc_stream_preview_create(static_cast<const std::uint8_t*>(data), length, &stream);
  return status == SC_STATUS_OK ? make_u64(env, stream) : throw_status(env, status);
}

napi_value stream_read(napi_env env, napi_callback_info info) {
  napi_value args[5];
  if (!get_args(env, info, 5, args)) return nullptr;
  std::uint64_t stream;
  std::uint64_t position;
  std::uint32_t offset;
  std::uint32_t length;
  if (!get_u64(env, args[0], &stream) || !get_u64(env, args[1], &position) ||
      !get_u32(env, args[3], &offset) || !get_u32(env, args[4], &length)) {
    return nullptr;
  }
  bool is_buffer = false;
  napi_is_buffer(env, args[2], &is_buffer);
  if (!is_buffer) {
    napi_throw_type_error(env, nullptr, "read destination must be a Buffer");
    return nullptr;
  }
  void* data = nullptr;
  std::size_t capacity = 0;
  napi_get_buffer_info(env, args[2], &data, &capacity);
  if (offset > capacity || length > capacity - offset) {
    napi_throw_range_error(env, nullptr, "read destination range is outside the Buffer");
    return nullptr;
  }
  std::size_t written = 0;
  auto* destination = static_cast<std::uint8_t*>(data) + offset;
  const sc_status status = sc_stream_read(stream, position, destination, length, &written);
  if (status != SC_STATUS_OK) return throw_status(env, status);
  napi_value output;
  napi_create_double(env, static_cast<double>(written), &output);
  return output;
}

void export_function(napi_env env, napi_value exports, const char* name, napi_callback callback) {
  napi_value function;
  napi_create_function(env, name, NAPI_AUTO_LENGTH, callback, nullptr, &function);
  napi_set_named_property(env, exports, name, function);
}

}  // namespace

NAPI_MODULE_INIT() {
  export_function(env, exports, "abiVersion", abi_version);
  export_function(env, exports, "engineCreate", engine_create);
  export_function(env, exports, "engineStart", handle_call<sc_engine_start>);
  export_function(env, exports, "engineState", engine_state);
  export_function(env, exports, "engineClose", handle_call<sc_engine_close>);
  export_function(env, exports, "engineRelease", handle_call<sc_engine_release>);
  export_function(env, exports, "taskCreate", task_create);
  export_function(env, exports, "taskCancel", handle_call<sc_task_cancel>);
  export_function(env, exports, "taskRelease", handle_call<sc_task_release>);
  export_function(env, exports, "eventPoll", event_poll);
  export_function(env, exports, "streamCreate", stream_create);
  export_function(env, exports, "streamRead", stream_read);
  export_function(env, exports, "streamCancel", handle_call<sc_stream_cancel>);
  export_function(env, exports, "streamClose", handle_call<sc_stream_close>);
  export_function(env, exports, "streamRelease", handle_call<sc_stream_release>);
  return exports;
}
