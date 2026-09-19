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
