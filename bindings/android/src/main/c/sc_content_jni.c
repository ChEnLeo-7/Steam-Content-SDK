#include <jni.h>
#include <stddef.h>
#include <stdint.h>

#include "sc/steam_content.h"

static void throw_exception(JNIEnv* env, const char* class_name, const char* message) {
  jclass exception_class = (*env)->FindClass(env, class_name);
  if (exception_class != NULL) {
    (*env)->ThrowNew(env, exception_class, message);
  }
}

static void throw_argument(JNIEnv* env, const char* message) {
  throw_exception(env, "java/lang/IllegalArgumentException", message);
}

static void throw_status(JNIEnv* env, sc_status status) {
  size_t length = 0;
  (void)sc_last_error_message(NULL, 0, &length);
  char fallback[] = "Steam Content SDK native call failed";
  char message[512];
  const char* text = fallback;
  if (length > 0 && length < sizeof(message)) {
    size_t actual = 0;
    if (sc_last_error_message((uint8_t*)message, length, &actual) == SC_STATUS_OK) {
      message[actual] = '\0';
      text = message;
    }
  }
  const char* class_name = status == SC_STATUS_INVALID_ARGUMENT
                               ? "java/lang/IllegalArgumentException"
                               : "java/lang/IllegalStateException";
  throw_exception(env, class_name, text);
}

JNIEXPORT jint JNICALL
Java_io_steamcontent_sdk_NativeBindings_abiMajor(JNIEnv* env, jobject instance) {
  (void)instance;
  sc_version version = {0};
  sc_status status = sc_abi_version(&version);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return -1;
  }
  return (jint)version.major;
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_abiFeatures(JNIEnv* env, jobject instance) {
  (void)instance;
  uint64_t features = 0;
  sc_status status = sc_abi_features(&features);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)features;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_engineInfo(JNIEnv* env, jobject instance, jlong handle) {
  (void)instance;
  if (handle <= 0) {
    throw_argument(env, "engine handle must be positive");
    return NULL;
  }
  sc_engine_info info = {0};
  info.struct_size = (uint32_t)sizeof(info);
  sc_status status = sc_engine_get_info((sc_engine_handle)handle, &info);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong values[6] = {(jlong)info.abi_major,  (jlong)info.abi_minor,      (jlong)info.engine_state,
                     (jlong)info.features,   (jlong)info.capabilities,   (jlong)info.struct_size};
  jlongArray result = (*env)->NewLongArray(env, 6);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 6, values);
  return result;
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_engineCreate(JNIEnv* env, jobject instance,
                                                      jint event_capacity) {
  (void)instance;
  if (event_capacity <= 0) {
    throw_argument(env, "eventCapacity must be positive");
    return 0;
  }
  sc_engine_options options = {.event_capacity = (uint32_t)event_capacity};
  sc_engine_handle engine = 0;
  sc_status status = sc_engine_create(&options, &engine);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)engine;
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_engineStart(JNIEnv* env, jobject instance, jlong handle) {
  (void)instance;
  if (handle <= 0) {
    throw_argument(env, "engine handle must be positive");
    return;
  }
  sc_status status = sc_engine_start((sc_engine_handle)handle);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT jobject JNICALL
Java_io_steamcontent_sdk_NativeBindings_enginePoll(JNIEnv* env, jobject instance, jlong handle,
                                                    jint timeout_ms) {
  (void)instance;
  if (handle <= 0 || timeout_ms < 0 || timeout_ms > 60000) {
    throw_argument(env, "invalid engine handle or poll timeout");
    return NULL;
  }
  sc_event event = {0};
  sc_status status = sc_event_poll((sc_engine_handle)handle, &event, (uint32_t)timeout_ms);
  if (status == SC_STATUS_NO_EVENT) return NULL;
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jclass event_class = (*env)->FindClass(env, "io/steamcontent/sdk/SteamContentEngine$Event");
  if (event_class == NULL) return NULL;
  jmethodID constructor = (*env)->GetMethodID(env, event_class, "<init>", "(IJJ)V");
  if (constructor == NULL) return NULL;
  return (*env)->NewObject(env, event_class, constructor, (jint)event.kind, (jlong)event.id,
                           (jlong)event.value);
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_engineRelease(JNIEnv* env, jobject instance, jlong handle) {
  (void)instance;
  if (handle <= 0) {
    throw_argument(env, "engine handle must be positive");
    return;
  }
  sc_status status = sc_engine_release((sc_engine_handle)handle);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_streamCreate(JNIEnv* env, jobject instance,
                                                      jbyteArray bytes) {
  (void)instance;
  if (bytes == NULL) {
    throw_argument(env, "stream bytes must not be null");
    return 0;
  }
  jsize length = (*env)->GetArrayLength(env, bytes);
  jbyte* data = length == 0 ? NULL : (*env)->GetByteArrayElements(env, bytes, NULL);
  if (length != 0 && data == NULL) return 0;
  sc_stream_handle stream = 0;
  sc_status status = sc_stream_preview_create((const uint8_t*)data, (size_t)length, &stream);
  if (data != NULL) (*env)->ReleaseByteArrayElements(env, bytes, data, JNI_ABORT);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)stream;
}

JNIEXPORT jint JNICALL
Java_io_steamcontent_sdk_NativeBindings_streamRead(JNIEnv* env, jobject instance, jlong handle,
                                                    jlong position, jbyteArray destination,
                                                    jint offset, jint length) {
  (void)instance;
  if (handle <= 0 || position < 0 || destination == NULL || offset < 0 || length < 0) {
    throw_argument(env, "invalid stream read arguments");
    return 0;
  }
  jsize capacity = (*env)->GetArrayLength(env, destination);
  if (offset > capacity - length) {
    throw_argument(env, "stream read range exceeds destination");
    return 0;
  }
  jbyte* data = length == 0 ? NULL : (*env)->GetByteArrayElements(env, destination, NULL);
  if (length != 0 && data == NULL) return 0;
  size_t written = 0;
  sc_status status = sc_stream_read((sc_stream_handle)handle, (uint64_t)position,
                                    data == NULL ? NULL : (uint8_t*)data + offset,
                                    (size_t)length, &written);
  if (data != NULL) (*env)->ReleaseByteArrayElements(env, destination, data, 0);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jint)written;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopCapabilities(JNIEnv* env, jobject instance,
                                                              jlong engine) {
  (void)instance;
  if (engine <= 0) {
    throw_argument(env, "engine handle must be positive");
    return NULL;
  }
  sc_workshop_capability_report report = {0};
  report.struct_size = (uint32_t)sizeof(report);
  sc_status status = sc_workshop_capabilities((sc_engine_handle)engine, &report);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong values[3] = {(jlong)report.provider, (jlong)report.abi, (jlong)report.known};
  jlongArray result = (*env)->NewLongArray(env, 3);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 3, values);
  return result;
}

/* Both mutations share one shape: request in, confirmed state out. */
static jlongArray workshop_interaction(JNIEnv* env, jlong engine, jlong item_id, jlong account_id,
                                       jboolean enabled, int favourite) {
  if (engine <= 0 || item_id <= 0 || account_id <= 0) {
    throw_argument(env, "a workshop interaction needs a positive engine, item, and account");
    return NULL;
  }
  sc_workshop_interaction_request request = {0};
  request.struct_size = (uint32_t)sizeof(request);
  request.item_id = (uint64_t)item_id;
  request.account_id = (uint64_t)account_id;
  request.enabled = enabled == JNI_TRUE ? 1u : 0u;
  sc_workshop_interaction_state state = {0};
  state.struct_size = (uint32_t)sizeof(state);
  sc_status status =
      favourite ? sc_workshop_set_favorited((sc_engine_handle)engine, &request, &state)
                : sc_workshop_set_subscribed((sc_engine_handle)engine, &request, &state);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong values[4] = {(jlong)state.item_id, (jlong)state.account_id, (jlong)state.enabled,
                     (jlong)state.source};
  jlongArray result = (*env)->NewLongArray(env, 4);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 4, values);
  return result;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopSetSubscribed(JNIEnv* env, jobject instance,
                                                              jlong engine, jlong item_id,
                                                              jlong account_id,
                                                              jboolean enabled) {
  (void)instance;
  return workshop_interaction(env, engine, item_id, account_id, enabled, 0);
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopSetFavorited(JNIEnv* env, jobject instance,
                                                             jlong engine, jlong item_id,
                                                             jlong account_id, jboolean enabled) {
  (void)instance;
  return workshop_interaction(env, engine, item_id, account_id, enabled, 1);
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_streamOpen(JNIEnv* env, jobject instance, jlong engine,
                                                   jlong app_id, jlong depot_id, jlong manifest_id,
                                                   jbyteArray file_path, jlong cache_capacity_bytes,
                                                   jint retry_limit) {
  (void)instance;
  if (engine <= 0 || app_id <= 0 || depot_id <= 0) {
    throw_argument(env, "range stream needs a positive engine, app, and depot");
    return 0;
  }
  if (file_path == NULL) {
    throw_argument(env, "range stream needs a file path");
    return 0;
  }
  /* The path is copied into the request and released with JNI_ABORT: the SDK never observes caller memory. */
  const jsize path_length = (*env)->GetArrayLength(env, file_path);
  if (path_length <= 0) {
    throw_argument(env, "range stream needs a non-empty file path");
    return 0;
  }
  jbyte* pinned = (*env)->GetByteArrayElements(env, file_path, NULL);
  if (pinned == NULL) return 0;
  sc_stream_request request = {0};
  request.struct_size = (uint32_t)sizeof(request);
  request.app_id = (uint64_t)app_id;
  request.depot_id = (uint64_t)depot_id;
  request.manifest_id = (uint64_t)manifest_id;
  request.file_path = (const uint8_t*)pinned;
  request.file_path_length = (size_t)path_length;
  request.cache_capacity_bytes = (uint64_t)(cache_capacity_bytes > 0 ? cache_capacity_bytes : 0);
  request.retry_limit = (uint32_t)(retry_limit > 0 ? retry_limit : 0);
  sc_stream_handle stream = 0;
  sc_status status = sc_stream_open((sc_engine_handle)engine, &request, &stream);
  (*env)->ReleaseByteArrayElements(env, file_path, pinned, JNI_ABORT);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)stream;
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_streamCancel(JNIEnv* env, jobject instance, jlong handle) {
  (void)instance;
  if (handle <= 0) {
    throw_argument(env, "stream handle must be positive");
    return;
  }
  sc_status status = sc_stream_cancel((sc_stream_handle)handle);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_streamRelease(JNIEnv* env, jobject instance, jlong handle) {
  (void)instance;
  if (handle <= 0) {
    throw_argument(env, "stream handle must be positive");
    return;
  }
  sc_status status = sc_stream_release((sc_stream_handle)handle);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT jint JNICALL
Java_io_steamcontent_sdk_NativeBindings_chunkChecksum(JNIEnv* env, jobject instance,
                                                       jbyteArray bytes) {
  (void)instance;
  if (bytes == NULL) {
    throw_argument(env, "chunk bytes must not be null");
    return 0;
  }
  jsize length = (*env)->GetArrayLength(env, bytes);
  jbyte* data = length == 0 ? NULL : (*env)->GetByteArrayElements(env, bytes, NULL);
  if (length != 0 && data == NULL) return 0;
  uint32_t checksum = 0;
  sc_status status = sc_chunk_checksum((const uint8_t*)data, (size_t)length, &checksum);
  if (data != NULL) (*env)->ReleaseByteArrayElements(env, bytes, data, JNI_ABORT);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jint)checksum;
}

JNIEXPORT jboolean JNICALL
Java_io_steamcontent_sdk_NativeBindings_chunkVerify(JNIEnv* env, jobject instance, jbyteArray bytes,
                                                     jint expected_checksum) {
  (void)instance;
  if (bytes == NULL) {
    throw_argument(env, "chunk bytes must not be null");
    return JNI_FALSE;
  }
  jsize length = (*env)->GetArrayLength(env, bytes);
  jbyte* data = length == 0 ? NULL : (*env)->GetByteArrayElements(env, bytes, NULL);
  if (length != 0 && data == NULL) return JNI_FALSE;
  uint8_t matches = 0;
  sc_status status =
      sc_chunk_verify((const uint8_t*)data, (size_t)length, (uint32_t)expected_checksum, &matches);
  if (data != NULL) (*env)->ReleaseByteArrayElements(env, bytes, data, JNI_ABORT);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return JNI_FALSE;
  }
  return matches != 0 ? JNI_TRUE : JNI_FALSE;
}

JNIEXPORT jbyteArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_chunkDecode(JNIEnv* env, jobject instance,
                                                     jbyteArray encrypted, jbyteArray key,
                                                     jint expected_checksum,
                                                     jint uncompressed_length) {
  (void)instance;
  if (encrypted == NULL || key == NULL) {
    throw_argument(env, "encrypted chunk and key must not be null");
    return NULL;
  }
  if (uncompressed_length < 0) {
    throw_argument(env, "uncompressed length must not be negative");
    return NULL;
  }
  jsize key_length = (*env)->GetArrayLength(env, key);
  if (key_length != 0 && key_length != 32) {
    throw_argument(env, "chunk key must be empty or 32 bytes");
    return NULL;
  }
  jsize length = (*env)->GetArrayLength(env, encrypted);
  jbyte* data = length == 0 ? NULL : (*env)->GetByteArrayElements(env, encrypted, NULL);
  if (length != 0 && data == NULL) return NULL;
  jbyte* key_bytes = key_length == 0 ? NULL : (*env)->GetByteArrayElements(env, key, NULL);
  if (key_length != 0 && key_bytes == NULL) {
    if (data != NULL) (*env)->ReleaseByteArrayElements(env, encrypted, data, JNI_ABORT);
    return NULL;
  }

  jbyteArray destination = (*env)->NewByteArray(env, uncompressed_length);
  if (destination == NULL) {
    if (key_bytes != NULL) (*env)->ReleaseByteArrayElements(env, key, key_bytes, JNI_ABORT);
    if (data != NULL) (*env)->ReleaseByteArrayElements(env, encrypted, data, JNI_ABORT);
    return NULL;
  }
  jbyte* output = uncompressed_length == 0 ? NULL : (*env)->GetByteArrayElements(env, destination, NULL);
  if (uncompressed_length != 0 && output == NULL) {
    if (key_bytes != NULL) (*env)->ReleaseByteArrayElements(env, key, key_bytes, JNI_ABORT);
    if (data != NULL) (*env)->ReleaseByteArrayElements(env, encrypted, data, JNI_ABORT);
    return NULL;
  }

  size_t written = 0;
  sc_status status =
      sc_chunk_decode((const uint8_t*)data, (size_t)length, (const uint8_t*)key_bytes,
                      (size_t)key_length, (uint32_t)expected_checksum,
                      (uint32_t)uncompressed_length, (uint8_t*)output,
                      (size_t)uncompressed_length, &written);

  if (key_bytes != NULL) (*env)->ReleaseByteArrayElements(env, key, key_bytes, JNI_ABORT);
  if (data != NULL) (*env)->ReleaseByteArrayElements(env, encrypted, data, JNI_ABORT);
  if (output != NULL) {
    (*env)->ReleaseByteArrayElements(env, destination, output,
                                     status == SC_STATUS_OK ? 0 : JNI_ABORT);
  }
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  if (written != (size_t)uncompressed_length) {
    throw_exception(env, "java/lang/IllegalStateException",
                    "chunk decode length disagrees with the stated uncompressed length");
    return NULL;
  }
  return destination;
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionCreate(JNIEnv* env, jobject instance, jlong handle) {
  (void)instance;
  if (handle <= 0) {
    throw_argument(env, "engine handle must be positive");
    return 0;
  }
  sc_session_handle session = 0;
  sc_status status = sc_session_create((sc_engine_handle)handle, &session);
  if (status == SC_STATUS_UNSUPPORTED) return 0;
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)session;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionCapabilities(JNIEnv* env, jobject instance,
                                                             jlong session) {
  (void)instance;
  if (session <= 0) {
    throw_argument(env, "session handle must be positive");
    return NULL;
  }
  sc_session_capabilities capabilities = {0};
  capabilities.struct_size = (uint32_t)sizeof(capabilities);
  sc_status status = sc_session_get_capabilities((sc_session_handle)session, &capabilities);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong values[2] = {(jlong)capabilities.available, (jlong)capabilities.known};
  jlongArray result = (*env)->NewLongArray(env, 2);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 2, values);
  return result;
}

JNIEXPORT jint JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionState(JNIEnv* env, jobject instance, jlong session) {
  (void)instance;
  if (session <= 0) {
    throw_argument(env, "session handle must be positive");
    return -1;
  }
  sc_session_state state = {0};
  state.struct_size = (uint32_t)sizeof(state);
  sc_status status = sc_session_get_state((sc_session_handle)session, &state);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return -1;
  }
  return (jint)state.state;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionPollEvent(JNIEnv* env, jobject instance,
                                                          jlong session, jint timeout_ms) {
  (void)instance;
  if (session <= 0 || timeout_ms < 0 || timeout_ms > 60000) {
    throw_argument(env, "invalid session handle or poll timeout");
    return NULL;
  }
  sc_session_event event = {0};
  event.struct_size = (uint32_t)sizeof(event);
  sc_status status = sc_session_poll_event((sc_session_handle)session, &event, (uint32_t)timeout_ms);
  if (status == SC_STATUS_NO_EVENT) return NULL;
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong values[2] = {(jlong)event.kind, (jlong)event.value};
  jlongArray result = (*env)->NewLongArray(env, 2);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 2, values);
  return result;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionChallenge(JNIEnv* env, jobject instance,
                                                          jlong session) {
  (void)instance;
  if (session <= 0) {
    throw_argument(env, "session handle must be positive");
    return NULL;
  }
  sc_session_challenge challenge = {0};
  challenge.struct_size = (uint32_t)sizeof(challenge);
  sc_status status = sc_session_get_challenge((sc_session_handle)session, &challenge);
  if (status == SC_STATUS_NO_EVENT) return NULL;
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong values[3] = {(jlong)challenge.kind, (jlong)challenge.id_length, (jlong)challenge.uri_length};
  jlongArray result = (*env)->NewLongArray(env, 3);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 3, values);
  return result;
}

JNIEXPORT jbyteArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionChallengeText(JNIEnv* env, jobject instance,
                                                              jlong session, jint field) {
  (void)instance;
  if (session <= 0) {
    throw_argument(env, "session handle must be positive");
    return NULL;
  }
  size_t length = 0;
  sc_status status = sc_session_challenge_text((sc_session_handle)session, (uint32_t)field, NULL, 0,
                                               &length);
  if (status == SC_STATUS_NO_EVENT) return NULL;
  if (status != SC_STATUS_OK && status != SC_STATUS_BUFFER_TOO_SMALL) {
    throw_status(env, status);
    return NULL;
  }
  jbyteArray result = (*env)->NewByteArray(env, (jsize)length);
  if (result == NULL) return NULL;
  if (length == 0) return result;
  jbyte* data = (*env)->GetByteArrayElements(env, result, NULL);
  if (data == NULL) return NULL;
  size_t written = 0;
  status = sc_session_challenge_text((sc_session_handle)session, (uint32_t)field, (uint8_t*)data,
                                     length, &written);
  if (status != SC_STATUS_OK) {
    (*env)->ReleaseByteArrayElements(env, result, data, JNI_ABORT);
    throw_status(env, status);
    return NULL;
  }
  (*env)->ReleaseByteArrayElements(env, result, data, 0);
  return result;
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionBeginAnonymousLogon(JNIEnv* env, jobject instance,
                                                                    jlong session) {
  (void)instance;
  if (session <= 0) {
    throw_argument(env, "session handle must be positive");
    return;
  }
  sc_status status = sc_session_begin_anonymous_logon((sc_session_handle)session);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionBeginAccountLogon(JNIEnv* env, jobject instance,
                                                                  jlong session, jbyteArray account,
                                                                  jbyteArray password) {
  (void)instance;
  if (session <= 0 || account == NULL || password == NULL) {
    throw_argument(env, "session handle, account, and password must be present");
    return;
  }
  jsize account_length = (*env)->GetArrayLength(env, account);
  jsize password_length = (*env)->GetArrayLength(env, password);
  jbyte* account_bytes =
      account_length == 0 ? NULL : (*env)->GetByteArrayElements(env, account, NULL);
  jbyte* password_bytes =
      password_length == 0 ? NULL : (*env)->GetByteArrayElements(env, password, NULL);
  if ((account_length != 0 && account_bytes == NULL) ||
      (password_length != 0 && password_bytes == NULL)) {
    if (account_bytes != NULL) (*env)->ReleaseByteArrayElements(env, account, account_bytes, JNI_ABORT);
    if (password_bytes != NULL)
      (*env)->ReleaseByteArrayElements(env, password, password_bytes, JNI_ABORT);
    return;
  }
  sc_status status = sc_session_begin_account_logon(
      (sc_session_handle)session, (const uint8_t*)account_bytes, (size_t)account_length,
      (const uint8_t*)password_bytes, (size_t)password_length);
  /* The password copy is dropped here; it is never retained by the host layer either. */
  if (account_bytes != NULL)
    (*env)->ReleaseByteArrayElements(env, account, account_bytes, JNI_ABORT);
  if (password_bytes != NULL)
    (*env)->ReleaseByteArrayElements(env, password, password_bytes, JNI_ABORT);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionRespondToChallenge(JNIEnv* env, jobject instance,
                                                                   jlong session,
                                                                   jbyteArray challenge_id,
                                                                   jbyteArray answer) {
  (void)instance;
  if (session <= 0 || challenge_id == NULL || answer == NULL) {
    throw_argument(env, "session handle, challenge id, and answer must be present");
    return;
  }
  jsize id_length = (*env)->GetArrayLength(env, challenge_id);
  jsize answer_length = (*env)->GetArrayLength(env, answer);
  jbyte* id_bytes = id_length == 0 ? NULL : (*env)->GetByteArrayElements(env, challenge_id, NULL);
  jbyte* answer_bytes =
      answer_length == 0 ? NULL : (*env)->GetByteArrayElements(env, answer, NULL);
  if ((id_length != 0 && id_bytes == NULL) || (answer_length != 0 && answer_bytes == NULL)) {
    if (id_bytes != NULL) (*env)->ReleaseByteArrayElements(env, challenge_id, id_bytes, JNI_ABORT);
    if (answer_bytes != NULL)
      (*env)->ReleaseByteArrayElements(env, answer, answer_bytes, JNI_ABORT);
    return;
  }
  sc_status status = sc_session_respond_to_challenge(
      (sc_session_handle)session, (const uint8_t*)id_bytes, (size_t)id_length,
      (const uint8_t*)answer_bytes, (size_t)answer_length);
  if (id_bytes != NULL) (*env)->ReleaseByteArrayElements(env, challenge_id, id_bytes, JNI_ABORT);
  if (answer_bytes != NULL)
    (*env)->ReleaseByteArrayElements(env, answer, answer_bytes, JNI_ABORT);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionRestore(JNIEnv* env, jobject instance, jlong session,
                                                        jbyteArray account, jbyteArray token) {
  (void)instance;
  if (session <= 0 || account == NULL || token == NULL) {
    throw_argument(env, "session handle, account, and token must be present");
    return;
  }
  jsize account_length = (*env)->GetArrayLength(env, account);
  jsize token_length = (*env)->GetArrayLength(env, token);
  jbyte* account_bytes =
      account_length == 0 ? NULL : (*env)->GetByteArrayElements(env, account, NULL);
  jbyte* token_bytes = token_length == 0 ? NULL : (*env)->GetByteArrayElements(env, token, NULL);
  if ((account_length != 0 && account_bytes == NULL) ||
      (token_length != 0 && token_bytes == NULL)) {
    if (account_bytes != NULL) (*env)->ReleaseByteArrayElements(env, account, account_bytes, JNI_ABORT);
    if (token_bytes != NULL) (*env)->ReleaseByteArrayElements(env, token, token_bytes, JNI_ABORT);
    return;
  }
  sc_status status = sc_session_restore((sc_session_handle)session, (const uint8_t*)account_bytes,
                                        (size_t)account_length, (const uint8_t*)token_bytes,
                                        (size_t)token_length);
  if (account_bytes != NULL)
    (*env)->ReleaseByteArrayElements(env, account, account_bytes, JNI_ABORT);
  if (token_bytes != NULL) (*env)->ReleaseByteArrayElements(env, token, token_bytes, JNI_ABORT);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionLogout(JNIEnv* env, jobject instance, jlong session) {
  (void)instance;
  if (session <= 0) {
    throw_argument(env, "session handle must be positive");
    return;
  }
  sc_status status = sc_session_logout((sc_session_handle)session);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT jbyteArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionLastError(JNIEnv* env, jobject instance,
                                                          jlong session) {
  (void)instance;
  if (session <= 0) {
    throw_argument(env, "session handle must be positive");
    return NULL;
  }
  size_t length = 0;
  sc_status status = sc_session_last_error((sc_session_handle)session, NULL, 0, &length);
  if (status == SC_STATUS_NO_EVENT) return NULL;
  if (status != SC_STATUS_OK && status != SC_STATUS_BUFFER_TOO_SMALL) {
    throw_status(env, status);
    return NULL;
  }
  jbyteArray result = (*env)->NewByteArray(env, (jsize)length);
  if (result == NULL) return NULL;
  if (length == 0) return result;
  jbyte* data = (*env)->GetByteArrayElements(env, result, NULL);
  if (data == NULL) return NULL;
  size_t written = 0;
  status = sc_session_last_error((sc_session_handle)session, (uint8_t*)data, length, &written);
  if (status != SC_STATUS_OK) {
    (*env)->ReleaseByteArrayElements(env, result, data, JNI_ABORT);
    throw_status(env, status);
    return NULL;
  }
  (*env)->ReleaseByteArrayElements(env, result, data, 0);
  return result;
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionRelease(JNIEnv* env, jobject instance,
                                                        jlong session) {
  (void)instance;
  if (session <= 0) {
    throw_argument(env, "session handle must be positive");
    return;
  }
  sc_status status = sc_session_release((sc_session_handle)session);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_engineCreateWithSettings(
    JNIEnv* env, jobject instance, jint event_capacity, jbyteArray trust_roots_pem, jint session_mode,
    jint transport, jint protocol_version, jint connect_attempts, jint connect_timeout_ms,
    jint read_timeout_ms, jint write_timeout_ms, jint handshake_timeout_ms,
    jbyteArray cm_candidates, jbyteArray storage_root, jbyteArray cdn_proxy, jbyteArray cm_proxy,
    jbyteArray cm_proxy_authorization) {
  (void)instance;
  if (event_capacity <= 0) {
    throw_argument(env, "eventCapacity must be positive");
    return 0;
  }
  /* Every optional input is a byte array the SDK copies out of, so each is pinned once, released with
     JNI_ABORT, and never observed by the caller after this call returns. The proxy authorization is pinned
     like any other route input: it crosses into native memory and stops there. */
  jbyteArray buffers[6] = {trust_roots_pem, cm_candidates, storage_root, cdn_proxy, cm_proxy,
                           cm_proxy_authorization};
  jbyte* pinned[6] = {NULL, NULL, NULL, NULL, NULL, NULL};
  jsize lengths[6] = {0, 0, 0, 0, 0, 0};
  for (int index = 0; index < 6; index++) {
    if (buffers[index] == NULL) continue;
    lengths[index] = (*env)->GetArrayLength(env, buffers[index]);
    if (lengths[index] == 0) continue;
    pinned[index] = (*env)->GetByteArrayElements(env, buffers[index], NULL);
    if (pinned[index] == NULL) {
      for (int release = 0; release < index; release++) {
        if (pinned[release] != NULL) {
          (*env)->ReleaseByteArrayElements(env, buffers[release], pinned[release], JNI_ABORT);
        }
      }
      return 0;
    }
  }
  sc_engine_settings settings = {0};
  settings.struct_size = (uint32_t)sizeof(settings);
  settings.event_capacity = (uint32_t)event_capacity;
  settings.trust_roots_pem = (const uint8_t*)pinned[0];
  settings.trust_roots_length = (size_t)lengths[0];
  settings.session_mode = (uint32_t)session_mode;
  settings.transport = (uint32_t)transport;
  settings.protocol_version = (uint32_t)protocol_version;
  settings.connect_attempts = (uint32_t)connect_attempts;
  settings.connect_timeout_ms = (uint32_t)connect_timeout_ms;
  settings.read_timeout_ms = (uint32_t)read_timeout_ms;
  settings.write_timeout_ms = (uint32_t)write_timeout_ms;
  settings.handshake_timeout_ms = (uint32_t)handshake_timeout_ms;
  settings.cm_candidates = (const uint8_t*)pinned[1];
  settings.cm_candidates_length = (size_t)lengths[1];
  settings.storage_root = (const uint8_t*)pinned[2];
  settings.storage_root_length = (size_t)lengths[2];
  settings.cdn_proxy = (const uint8_t*)pinned[3];
  settings.cdn_proxy_length = (size_t)lengths[3];
  settings.cm_proxy = (const uint8_t*)pinned[4];
  settings.cm_proxy_length = (size_t)lengths[4];
  settings.cm_proxy_authorization = (const uint8_t*)pinned[5];
  settings.cm_proxy_authorization_length = (size_t)lengths[5];
  sc_engine_handle engine = 0;
  sc_status status = sc_engine_create_with_settings(&settings, &engine);
  for (int index = 0; index < 6; index++) {
    if (pinned[index] != NULL) {
      (*env)->ReleaseByteArrayElements(env, buffers[index], pinned[index], JNI_ABORT);
    }
  }
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)engine;
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_downloadStart(JNIEnv* env, jobject instance, jlong engine,
                                                       jlong app_id, jlong depot_id,
                                                       jlong manifest_id, jbyteArray destination) {
  (void)instance;
  if (engine <= 0 || app_id <= 0 || depot_id <= 0) {
    throw_argument(env, "download start needs a positive engine, app, and depot");
    return 0;
  }
  /* The destination is copied into the request and released with JNI_ABORT, so the SDK never observes caller
     memory after this call returns. */
  jbyte* pinned = NULL;
  jsize pinned_length = 0;
  if (destination != NULL) {
    pinned_length = (*env)->GetArrayLength(env, destination);
    if (pinned_length > 0) {
      pinned = (*env)->GetByteArrayElements(env, destination, NULL);
      if (pinned == NULL) return 0;
    }
  }
  sc_download_request request = {0};
  request.struct_size = (uint32_t)sizeof(request);
  request.app_id = (uint64_t)app_id;
  request.depot_id = (uint64_t)depot_id;
  request.manifest_id = (uint64_t)manifest_id;
  request.destination = (const uint8_t*)pinned;
  request.destination_length = (size_t)pinned_length;
  sc_task_handle task = 0;
  sc_status status = sc_download_start((sc_engine_handle)engine, &request, &task);
  if (pinned != NULL) {
    (*env)->ReleaseByteArrayElements(env, destination, pinned, JNI_ABORT);
  }
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)task;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_taskGetStatus(JNIEnv* env, jobject instance, jlong task) {
  (void)instance;
  if (task <= 0) {
    throw_argument(env, "task handle must be positive");
    return NULL;
  }
  sc_task_status status_snapshot = {0};
  status_snapshot.struct_size = (uint32_t)sizeof(status_snapshot);
  sc_status status = sc_task_get_status((sc_task_handle)task, &status_snapshot);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong values[9] = {
      (jlong)status_snapshot.state,          (jlong)status_snapshot.network_bytes,
      (jlong)status_snapshot.decoded_bytes,  (jlong)status_snapshot.written_bytes,
      (jlong)status_snapshot.committed_bytes, (jlong)status_snapshot.cache_bytes,
      (jlong)status_snapshot.duplicate_bytes, (jlong)status_snapshot.total_decoded_bytes,
      (jlong)status_snapshot.error_ordinal};
  jlongArray result = (*env)->NewLongArray(env, 9);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 9, values);
  return result;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_taskPollEvent(JNIEnv* env, jobject instance, jlong task,
                                                       jint timeout_ms) {
  (void)instance;
  if (task <= 0 || timeout_ms < 0 || timeout_ms > 60000) {
    throw_argument(env, "invalid task handle or poll timeout");
    return NULL;
  }
  sc_event event = {0};
  sc_status status = sc_task_poll_event((sc_task_handle)task, &event, (uint32_t)timeout_ms);
  if (status == SC_STATUS_NO_EVENT) return NULL;
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong values[2] = {(jlong)event.kind, (jlong)event.value};
  jlongArray result = (*env)->NewLongArray(env, 2);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 2, values);
  return result;
}

JNIEXPORT jbyteArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_taskLastError(JNIEnv* env, jobject instance, jlong task) {
  (void)instance;
  if (task <= 0) {
    throw_argument(env, "task handle must be positive");
    return NULL;
  }
  size_t length = 0;
  sc_status status = sc_task_last_error((sc_task_handle)task, NULL, 0, &length);
  if (status == SC_STATUS_NO_EVENT) return NULL;
  if (status != SC_STATUS_OK && status != SC_STATUS_BUFFER_TOO_SMALL) {
    throw_status(env, status);
    return NULL;
  }
  jbyteArray result = (*env)->NewByteArray(env, (jsize)length);
  if (result == NULL) return NULL;
  if (length == 0) return result;
  jbyte* data = (*env)->GetByteArrayElements(env, result, NULL);
  if (data == NULL) return NULL;
  size_t written = 0;
  status = sc_task_last_error((sc_task_handle)task, (uint8_t*)data, length, &written);
  if (status != SC_STATUS_OK) {
    (*env)->ReleaseByteArrayElements(env, result, data, JNI_ABORT);
    throw_status(env, status);
    return NULL;
  }
  (*env)->ReleaseByteArrayElements(env, result, data, 0);
  return result;
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_taskCancel(JNIEnv* env, jobject instance, jlong task) {
  (void)instance;
  if (task <= 0) {
    throw_argument(env, "task handle must be positive");
    return;
  }
  sc_status status = sc_task_cancel((sc_task_handle)task);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_taskPause(JNIEnv* env, jobject instance, jlong task) {
  (void)instance;
  sc_status status = sc_task_pause((sc_task_handle)task);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_taskResume(JNIEnv* env, jobject instance, jlong task) {
  (void)instance;
  sc_status status = sc_task_resume((sc_task_handle)task);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_taskRelease(JNIEnv* env, jobject instance, jlong task) {
  (void)instance;
  if (task <= 0) {
    throw_argument(env, "task handle must be positive");
    return;
  }
  sc_status status = sc_task_release((sc_task_handle)task);
  if (status != SC_STATUS_OK) throw_status(env, status);
}
