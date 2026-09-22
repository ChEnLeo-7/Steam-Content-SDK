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
