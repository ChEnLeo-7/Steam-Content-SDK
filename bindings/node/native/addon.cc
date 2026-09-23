#include <node_api.h>

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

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
    case SC_STATUS_BUFFER_TOO_SMALL:
      return "BUFFER_TOO_SMALL";
    case SC_STATUS_INVALID_STRUCT_SIZE:
      return "INVALID_STRUCT_SIZE";
    case SC_STATUS_UNSUPPORTED:
      return "UNSUPPORTED";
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

// Rejects locally with the addon's status convention when the C ABI has no call to make, for example a
// settings object that leaves out the event capacity the caller must resolve.
napi_value throw_status_message(napi_env env, sc_status status, const char* message) {
  napi_value text;
  napi_value error;
  napi_value value;
  napi_create_string_utf8(env, message, NAPI_AUTO_LENGTH, &text);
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

bool is_absent(napi_env env, napi_value value) {
  napi_valuetype type = napi_undefined;
  if (napi_typeof(env, value, &type) != napi_ok) return false;
  return type == napi_undefined || type == napi_null;
}

// Copies a JS string into UTF-8 bytes owned here, so the pointer handed to the C ABI stays valid for
// the whole call and is released with the vector. A missing field is the empty field.
bool get_text_field(napi_env env, napi_value value, const char* label,
                    std::vector<std::uint8_t>* storage) {
  if (is_absent(env, value)) return true;
  napi_valuetype type = napi_undefined;
  if (napi_typeof(env, value, &type) != napi_ok) return false;
  if (type != napi_string) {
    const std::string message = std::string(label) + " must be a string";
    napi_throw_type_error(env, nullptr, message.c_str());
    return false;
  }
  std::size_t length = 0;
  if (napi_get_value_string_utf8(env, value, nullptr, 0, &length) != napi_ok) {
    napi_throw_type_error(env, nullptr, label);
    return false;
  }
  // The copy writes `length` bytes plus one terminator, so the buffer is one byte longer than the text.
  storage->resize(length + 1);
  std::size_t written = 0;
  if (napi_get_value_string_utf8(env, value, reinterpret_cast<char*>(storage->data()),
                                 storage->size(), &written) != napi_ok) {
    storage->clear();
    napi_throw_type_error(env, nullptr, label);
    return false;
  }
  storage->resize(written);
  return true;
}

// Copies a Buffer or Uint8Array into byte storage owned here. A missing field is the empty field.
bool get_byte_field(napi_env env, napi_value value, const char* label,
                    std::vector<std::uint8_t>* storage) {
  if (is_absent(env, value)) return true;
  bool is_buffer = false;
  if (napi_is_buffer(env, value, &is_buffer) != napi_ok) return false;
  if (is_buffer) {
    void* data = nullptr;
    std::size_t length = 0;
    if (napi_get_buffer_info(env, value, &data, &length) != napi_ok) return false;
    const auto* bytes = static_cast<const std::uint8_t*>(data);
    storage->assign(bytes, bytes + length);
    return true;
  }
  bool is_typed_array = false;
  if (napi_is_typedarray(env, value, &is_typed_array) != napi_ok || !is_typed_array) {
    const std::string message = std::string(label) + " must be a Buffer or Uint8Array";
    napi_throw_type_error(env, nullptr, message.c_str());
    return false;
  }
  napi_typedarray_type element_type = napi_uint8_array;
  std::size_t length = 0;
  void* data = nullptr;
  napi_value array_buffer;
  std::size_t byte_offset = 0;
  if (napi_get_typedarray_info(env, value, &element_type, &length, &data, &array_buffer,
                               &byte_offset) != napi_ok ||
      element_type != napi_uint8_array) {
    const std::string message = std::string(label) + " must be a Buffer or Uint8Array";
    napi_throw_type_error(env, nullptr, message.c_str());
    return false;
  }
  const auto* bytes = static_cast<const std::uint8_t*>(data);
  storage->assign(bytes, bytes + length);
  return true;
}

// Reads an optional unsigned 32-bit field. A missing field is zero, which the C ABI reads as "the
// library default"; a present value must be a number the field can hold.
bool get_optional_u32(napi_env env, napi_value object, const char* name, std::uint32_t* output) {
  napi_value value;
  if (napi_get_named_property(env, object, name, &value) != napi_ok) {
    napi_throw_type_error(env, nullptr, name);
    return false;
  }
  if (is_absent(env, value)) {
    *output = 0;
    return true;
  }
  napi_valuetype type = napi_undefined;
  if (napi_typeof(env, value, &type) != napi_ok) return false;
  if (type != napi_number) {
    const std::string message = std::string(name) + " must be a number";
    napi_throw_type_error(env, nullptr, message.c_str());
    return false;
  }
  double number = 0;
  if (napi_get_value_double(env, value, &number) != napi_ok || !(number >= 0.0) ||
      number > 4294967295.0 || number != static_cast<double>(static_cast<std::uint32_t>(number))) {
    const std::string message = std::string(name) + " must be an unsigned 32-bit integer";
    napi_throw_range_error(env, nullptr, message.c_str());
    return false;
  }
  *output = static_cast<std::uint32_t>(number);
  return true;
}

const std::uint8_t* bytes_or_null(const std::vector<std::uint8_t>& storage) {
  return storage.empty() ? nullptr : storage.data();
}

// Reads one required string argument into storage owned here. Session credentials and challenge text
// take this path, so the bytes live only for the native call this function serves.
bool get_text_argument(napi_env env, napi_value value, const char* label, std::string* output) {
  napi_valuetype type = napi_undefined;
  if (napi_typeof(env, value, &type) != napi_ok || type != napi_string) {
    const std::string message = std::string(label) + " must be a string";
    napi_throw_type_error(env, nullptr, message.c_str());
    return false;
  }
  std::size_t length = 0;
  if (napi_get_value_string_utf8(env, value, nullptr, 0, &length) != napi_ok) {
    napi_throw_type_error(env, nullptr, label);
    return false;
  }
  output->resize(length + 1);
  std::size_t written = 0;
  if (napi_get_value_string_utf8(env, value, output->data(), output->size(), &written) != napi_ok) {
    output->clear();
    napi_throw_type_error(env, nullptr, label);
    return false;
  }
  output->resize(written);
  return true;
}

void zero_secret(std::string* secret) {
  std::fill(secret->begin(), secret->end(), '\0');
  secret->clear();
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

// Creates an engine from host-owned settings, optionally bootstrapping a session. Every byte span is
// copied into storage owned by this call, so the C ABI never observes caller memory after it returns.
// The CM proxy authorization is only ever written into that copy: it is never logged or echoed.
napi_value engine_create_with_settings(napi_env env, napi_callback_info info) {
  napi_value args[1];
  if (!get_args(env, info, 1, args)) return nullptr;

  napi_valuetype settings_type = napi_undefined;
  if (napi_typeof(env, args[0], &settings_type) != napi_ok || settings_type != napi_object) {
    napi_throw_type_error(env, nullptr, "engine settings must be an object");
    return nullptr;
  }

  napi_value capacity_value;
  if (napi_get_named_property(env, args[0], "eventCapacity", &capacity_value) != napi_ok) {
    napi_throw_type_error(env, nullptr, "engine settings must be an object");
    return nullptr;
  }
  std::uint32_t event_capacity = 0;
  if (!is_absent(env, capacity_value)) {
    napi_valuetype capacity_type = napi_undefined;
    if (napi_typeof(env, capacity_value, &capacity_type) != napi_ok) {
      napi_throw_type_error(env, nullptr, "eventCapacity must be a number");
      return nullptr;
    }
    if (capacity_type != napi_number) {
      napi_throw_type_error(env, nullptr, "eventCapacity must be a number");
      return nullptr;
    }
    double number = 0;
    if (napi_get_value_double(env, capacity_value, &number) != napi_ok) {
      napi_throw_type_error(env, nullptr, "eventCapacity must be a number");
      return nullptr;
    }
    if (number >= 1.0 && number <= 4294967295.0 &&
        number == static_cast<double>(static_cast<std::uint32_t>(number))) {
      event_capacity = static_cast<std::uint32_t>(number);
    }
  }
  if (event_capacity == 0) {
    // The C ABI publishes 64 when the capacity field is zero. This entry point takes the resolved
    // value instead, so a caller that skips the JS surface cannot silently get a capacity it did not
    // ask for; the JS surface supplies the published default before calling here.
    return throw_status_message(env, SC_STATUS_INVALID_ARGUMENT,
                                "event capacity must be a positive 32-bit integer");
  }

  std::vector<std::uint8_t> trust_roots;
  std::vector<std::uint8_t> cm_candidates;
  std::vector<std::uint8_t> storage_root;
  std::vector<std::uint8_t> cdn_proxy;
  std::vector<std::uint8_t> cm_proxy;
  std::vector<std::uint8_t> cm_proxy_authorization;
  napi_value value;
  if (napi_get_named_property(env, args[0], "trustRootsPem", &value) != napi_ok) return nullptr;
  if (!get_byte_field(env, value, "trustRootsPem", &trust_roots)) return nullptr;
  if (napi_get_named_property(env, args[0], "cmCandidates", &value) != napi_ok) return nullptr;
  if (!get_text_field(env, value, "cmCandidates", &cm_candidates)) return nullptr;
  if (napi_get_named_property(env, args[0], "storageRoot", &value) != napi_ok) return nullptr;
  if (!get_text_field(env, value, "storageRoot", &storage_root)) return nullptr;
  if (napi_get_named_property(env, args[0], "cdnProxy", &value) != napi_ok) return nullptr;
  if (!get_text_field(env, value, "cdnProxy", &cdn_proxy)) return nullptr;
  if (napi_get_named_property(env, args[0], "cmProxy", &value) != napi_ok) return nullptr;
  if (!get_text_field(env, value, "cmProxy", &cm_proxy)) return nullptr;
  if (napi_get_named_property(env, args[0], "cmProxyAuthorization", &value) != napi_ok) {
    return nullptr;
  }
  if (!get_text_field(env, value, "cmProxyAuthorization", &cm_proxy_authorization)) return nullptr;

  std::uint32_t session_mode = 0;
  std::uint32_t transport = 0;
  std::uint32_t protocol_version = 0;
  std::uint32_t connect_attempts = 0;
  std::uint32_t connect_timeout_ms = 0;
  std::uint32_t read_timeout_ms = 0;
  std::uint32_t write_timeout_ms = 0;
  std::uint32_t handshake_timeout_ms = 0;
  if (!get_optional_u32(env, args[0], "sessionMode", &session_mode)) return nullptr;
  if (!get_optional_u32(env, args[0], "transport", &transport)) return nullptr;
  if (!get_optional_u32(env, args[0], "protocolVersion", &protocol_version)) return nullptr;
  if (!get_optional_u32(env, args[0], "connectAttempts", &connect_attempts)) return nullptr;
  if (!get_optional_u32(env, args[0], "connectTimeoutMs", &connect_timeout_ms)) return nullptr;
  if (!get_optional_u32(env, args[0], "readTimeoutMs", &read_timeout_ms)) return nullptr;
  if (!get_optional_u32(env, args[0], "writeTimeoutMs", &write_timeout_ms)) return nullptr;
  if (!get_optional_u32(env, args[0], "handshakeTimeoutMs", &handshake_timeout_ms)) return nullptr;

  // The full layout is declared, so every appended settings group is present for this release.
  sc_engine_settings settings{};
  settings.struct_size = sizeof(settings);
  settings.event_capacity = event_capacity;
  settings.trust_roots_pem = bytes_or_null(trust_roots);
  settings.trust_roots_length = trust_roots.size();
  settings.session_mode = session_mode;
  settings.transport = transport;
  settings.protocol_version = protocol_version;
  settings.connect_attempts = connect_attempts;
  settings.connect_timeout_ms = connect_timeout_ms;
  settings.read_timeout_ms = read_timeout_ms;
  settings.write_timeout_ms = write_timeout_ms;
  settings.handshake_timeout_ms = handshake_timeout_ms;
  settings.cm_candidates = bytes_or_null(cm_candidates);
  settings.cm_candidates_length = cm_candidates.size();
  settings.storage_root = bytes_or_null(storage_root);
  settings.storage_root_length = storage_root.size();
  settings.cdn_proxy = bytes_or_null(cdn_proxy);
  settings.cdn_proxy_length = cdn_proxy.size();
  settings.cm_proxy = bytes_or_null(cm_proxy);
  settings.cm_proxy_length = cm_proxy.size();
  settings.cm_proxy_authorization = bytes_or_null(cm_proxy_authorization);
  settings.cm_proxy_authorization_length = cm_proxy_authorization.size();

  sc_engine_handle engine = 0;
  const sc_status status = sc_engine_create_with_settings(&settings, &engine);
  // The authorization copy is dropped here. It is never logged, echoed in a diagnostic, or retained.
  std::fill(cm_proxy_authorization.begin(), cm_proxy_authorization.end(), std::uint8_t{0});
  cm_proxy_authorization.clear();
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

napi_value session_create(napi_env env, napi_callback_info info) {
  napi_value args[1];
  if (!get_args(env, info, 1, args)) return nullptr;
  std::uint64_t engine;
  if (!get_u64(env, args[0], &engine)) return nullptr;
  sc_session_handle session = 0;
  const sc_status status = sc_session_create(engine, &session);
  return status == SC_STATUS_OK ? make_u64(env, session) : throw_status(env, status);
}

napi_value session_capabilities(napi_env env, napi_callback_info info) {
  napi_value args[1];
  if (!get_args(env, info, 1, args)) return nullptr;
  std::uint64_t session;
  if (!get_u64(env, args[0], &session)) return nullptr;
  sc_session_capabilities capabilities{};
  capabilities.struct_size = sizeof(capabilities);
  const sc_status status = sc_session_get_capabilities(session, &capabilities);
  if (status != SC_STATUS_OK) return throw_status(env, status);

  napi_value output;
  napi_create_object(env, &output);
  napi_set_named_property(env, output, "available", make_u64(env, capabilities.available));
  napi_set_named_property(env, output, "known", make_u64(env, capabilities.known));
  return output;
}

napi_value session_state(napi_env env, napi_callback_info info) {
  napi_value args[1];
  if (!get_args(env, info, 1, args)) return nullptr;
  std::uint64_t session;
  if (!get_u64(env, args[0], &session)) return nullptr;
  sc_session_state state{};
  state.struct_size = sizeof(state);
  const sc_status status = sc_session_get_state(session, &state);
  if (status != SC_STATUS_OK) return throw_status(env, status);
  napi_value output;
  napi_create_uint32(env, state.state, &output);
  return output;
}

napi_value session_poll_event(napi_env env, napi_callback_info info) {
  napi_value args[2];
  if (!get_args(env, info, 2, args)) return nullptr;
  std::uint64_t session;
  std::uint32_t timeout;
  if (!get_u64(env, args[0], &session) || !get_u32(env, args[1], &timeout)) return nullptr;
  sc_session_event event{};
  event.struct_size = sizeof(event);
  const sc_status status = sc_session_poll_event(session, &event, timeout);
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
  napi_set_named_property(env, output, "value", make_u64(env, event.value));
  return output;
}

napi_value session_challenge(napi_env env, napi_callback_info info) {
  napi_value args[1];
  if (!get_args(env, info, 1, args)) return nullptr;
  std::uint64_t session;
  if (!get_u64(env, args[0], &session)) return nullptr;
  sc_session_challenge challenge{};
  challenge.struct_size = sizeof(challenge);
  const sc_status status = sc_session_get_challenge(session, &challenge);
  if (status == SC_STATUS_NO_EVENT) {
    napi_value output;
    napi_get_null(env, &output);
    return output;
  }
  if (status != SC_STATUS_OK) return throw_status(env, status);

  napi_value output;
  napi_value value;
  napi_create_object(env, &output);
  napi_create_uint32(env, challenge.kind, &value);
  napi_set_named_property(env, output, "kind", value);
  napi_set_named_property(env, output, "idLength", make_u64(env, challenge.id_length));
  napi_set_named_property(env, output, "uriLength", make_u64(env, challenge.uri_length));
  return output;
}

napi_value session_challenge_text(napi_env env, napi_callback_info info) {
  napi_value args[2];
  if (!get_args(env, info, 2, args)) return nullptr;
  std::uint64_t session;
  std::uint32_t field;
  if (!get_u64(env, args[0], &session) || !get_u32(env, args[1], &field)) return nullptr;

  std::size_t length = 0;
  sc_status status = sc_session_challenge_text(session, field, nullptr, 0, &length);
  if (status == SC_STATUS_NO_EVENT) {
    napi_value output;
    napi_get_null(env, &output);
    return output;
  }
  if (status != SC_STATUS_OK && status != SC_STATUS_BUFFER_TOO_SMALL) {
    return throw_status(env, status);
  }
  std::string text(length, '\0');
  if (length != 0) {
    std::size_t written = 0;
    status = sc_session_challenge_text(session, field, reinterpret_cast<std::uint8_t*>(text.data()),
                                       text.size(), &written);
    if (status != SC_STATUS_OK) return throw_status(env, status);
    text.resize(written);
  }
  napi_value output;
  napi_create_string_utf8(env, text.c_str(), text.size(), &output);
  return output;
}

napi_value session_begin_anonymous_logon(napi_env env, napi_callback_info info) {
  napi_value args[1];
  if (!get_args(env, info, 1, args)) return nullptr;
  std::uint64_t session;
  if (!get_u64(env, args[0], &session)) return nullptr;
  const sc_status status = sc_session_begin_anonymous_logon(session);
  return status == SC_STATUS_OK ? undefined(env) : throw_status(env, status);
}

napi_value session_begin_account_logon(napi_env env, napi_callback_info info) {
  napi_value args[3];
  if (!get_args(env, info, 3, args)) return nullptr;
  std::uint64_t session;
  if (!get_u64(env, args[0], &session)) return nullptr;
  std::string account_name;
  std::string password;
  if (!get_text_argument(env, args[1], "accountName", &account_name)) return nullptr;
  if (!get_text_argument(env, args[2], "password", &password)) return nullptr;
  const sc_status status = sc_session_begin_account_logon(
      session, reinterpret_cast<const std::uint8_t*>(account_name.data()), account_name.size(),
      reinterpret_cast<const std::uint8_t*>(password.data()), password.size());
  // The password copy exists only for this call. It is never logged, echoed, or retained.
  zero_secret(&password);
  return status == SC_STATUS_OK ? undefined(env) : throw_status(env, status);
}

napi_value session_respond_to_challenge(napi_env env, napi_callback_info info) {
  napi_value args[3];
  if (!get_args(env, info, 3, args)) return nullptr;
  std::uint64_t session;
  if (!get_u64(env, args[0], &session)) return nullptr;
  std::string challenge_id;
  std::string answer;
  if (!get_text_argument(env, args[1], "id", &challenge_id)) return nullptr;
  if (!get_text_argument(env, args[2], "answer", &answer)) return nullptr;
  const sc_status status = sc_session_respond_to_challenge(
      session, reinterpret_cast<const std::uint8_t*>(challenge_id.data()), challenge_id.size(),
      reinterpret_cast<const std::uint8_t*>(answer.data()), answer.size());
  // A Guard answer is a credential for one call; the copy is dropped here like a password.
  zero_secret(&answer);
  return status == SC_STATUS_OK ? undefined(env) : throw_status(env, status);
}

napi_value session_restore(napi_env env, napi_callback_info info) {
  napi_value args[3];
  if (!get_args(env, info, 3, args)) return nullptr;
  std::uint64_t session;
  if (!get_u64(env, args[0], &session)) return nullptr;
  std::string account_name;
  std::string token;
  if (!get_text_argument(env, args[1], "accountName", &account_name)) return nullptr;
  if (!get_text_argument(env, args[2], "token", &token)) return nullptr;
  const sc_status status = sc_session_restore(
      session, reinterpret_cast<const std::uint8_t*>(account_name.data()), account_name.size(),
      reinterpret_cast<const std::uint8_t*>(token.data()), token.size());
  // The restore token exists only for this call. It is never logged, echoed, or retained.
  zero_secret(&token);
  return status == SC_STATUS_OK ? undefined(env) : throw_status(env, status);
}

napi_value session_last_error(napi_env env, napi_callback_info info) {
  napi_value args[1];
  if (!get_args(env, info, 1, args)) return nullptr;
  std::uint64_t session;
  if (!get_u64(env, args[0], &session)) return nullptr;

  std::size_t length = 0;
  sc_status status = sc_session_last_error(session, nullptr, 0, &length);
  if (status == SC_STATUS_NO_EVENT) {
    napi_value output;
    napi_get_null(env, &output);
    return output;
  }
  if (status != SC_STATUS_OK && status != SC_STATUS_BUFFER_TOO_SMALL) {
    return throw_status(env, status);
  }
  std::string text(length, '\0');
  if (length != 0) {
    std::size_t written = 0;
    status = sc_session_last_error(session, reinterpret_cast<std::uint8_t*>(text.data()),
                                   text.size(), &written);
    if (status != SC_STATUS_OK) return throw_status(env, status);
    text.resize(written);
  }
  napi_value output;
  napi_create_string_utf8(env, text.c_str(), text.size(), &output);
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
  export_function(env, exports, "engineCreateWithSettings", engine_create_with_settings);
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
  export_function(env, exports, "sessionCreate", session_create);
  export_function(env, exports, "sessionCapabilities", session_capabilities);
  export_function(env, exports, "sessionState", session_state);
  export_function(env, exports, "sessionPollEvent", session_poll_event);
  export_function(env, exports, "sessionChallenge", session_challenge);
  export_function(env, exports, "sessionChallengeText", session_challenge_text);
  export_function(env, exports, "sessionBeginAnonymousLogon", session_begin_anonymous_logon);
  export_function(env, exports, "sessionBeginAccountLogon", session_begin_account_logon);
  export_function(env, exports, "sessionRespondToChallenge", session_respond_to_challenge);
  export_function(env, exports, "sessionRestore", session_restore);
  export_function(env, exports, "sessionLogout", handle_call<sc_session_logout>);
  export_function(env, exports, "sessionLastError", session_last_error);
  export_function(env, exports, "sessionRelease", handle_call<sc_session_release>);
  return exports;
}
