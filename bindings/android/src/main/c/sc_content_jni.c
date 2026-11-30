#include <jni.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

#include "sc/steam_content.h"

/* Keep the additive Kotlin/JNI field vocabulary mechanically tied to the public C ordinal. The generic field
   bridge below carries the SDK-produced uint64 value without narrowing it through a signed native type. */
_Static_assert(SC_WORKSHOP_ITEM_CONTENT_MANIFEST == 18,
               "Workshop content-manifest ordinal must remain append-only");

static void throw_exception(JNIEnv* env, const char* class_name, const char* message) {
  jclass exception_class = (*env)->FindClass(env, class_name);
  if (exception_class != NULL) {
    (*env)->ThrowNew(env, exception_class, message);
  }
}

static void throw_argument(JNIEnv* env, const char* message) {
  throw_exception(env, "java/lang/IllegalArgumentException", message);
}

/* A volatile byte loop keeps the wipe observable to an optimizing compiler. Every caller supplies the exact
   allocation length, so the write is bounded even on an error path. */
static void secure_wipe(void* memory, size_t length) {
  volatile uint8_t* bytes = (volatile uint8_t*)memory;
  while (length > 0) {
    *bytes++ = 0;
    length--;
  }
}

static void secure_free(void* memory, size_t length) {
  if (memory != NULL) {
    secure_wipe(memory, length);
    free(memory);
  }
}

/* Secret inputs use an owned native copy rather than GetByteArrayElements: JNI is allowed to return direct
   caller-array storage, which must never be wiped by native cleanup. */
static int copy_secret_bytes(JNIEnv* env, jbyteArray source, jbyte** out_bytes, size_t* out_length,
                             const char* label) {
  *out_bytes = NULL;
  *out_length = 0;
  if (source == NULL) return 1;
  jsize length = (*env)->GetArrayLength(env, source);
  if (length <= 0) return 1;
  jbyte* copy = malloc((size_t)length);
  if (copy == NULL) {
    throw_exception(env, "java/lang/OutOfMemoryError", label);
    return 0;
  }
  (*env)->GetByteArrayRegion(env, source, 0, length, copy);
  if ((*env)->ExceptionCheck(env)) {
    secure_free(copy, (size_t)length);
    return 0;
  }
  *out_bytes = copy;
  *out_length = (size_t)length;
  return 1;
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
Java_io_steamcontent_sdk_NativeBindings_engineRetainDownloadTasks(JNIEnv* env, jobject instance,
                                                                  jlong handle) {
  (void)instance;
  if (handle <= 0) {
    throw_argument(env, "engine handle must be positive");
    return;
  }
  sc_status status = sc_engine_set_task_retention(
      (sc_engine_handle)handle, SC_ENGINE_TASK_RETENTION_AFTER_CLOSE);
  if (status != SC_STATUS_OK) throw_status(env, status);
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
Java_io_steamcontent_sdk_NativeBindings_streamReadEx(JNIEnv* env, jobject instance, jlong handle,
                                                       jlong position, jbyteArray destination,
                                                       jint offset, jint length) {
  (void)instance;
  if (handle <= 0 || position < 0 || destination == NULL || offset < 0 || length < 0) {
    throw_argument(env, "invalid extended stream read arguments");
    return NULL;
  }
  jsize capacity = (*env)->GetArrayLength(env, destination);
  if (offset > capacity - length) {
    throw_argument(env, "extended stream read range exceeds destination");
    return NULL;
  }
  jbyte* data = length == 0 ? NULL : (*env)->GetByteArrayElements(env, destination, NULL);
  if (length != 0 && data == NULL) return NULL;
  sc_stream_read_result result = {0};
  result.struct_size = (uint32_t)sizeof(result);
  sc_status status = sc_stream_read_ex((sc_stream_handle)handle, (uint64_t)position,
                                       data == NULL ? NULL : (uint8_t*)data + offset,
                                       (size_t)length, &result);
  if (data != NULL) (*env)->ReleaseByteArrayElements(env, destination, data, 0);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong values[4] = {(jlong)result.written, (jlong)result.failure,
                     (jlong)result.generation, (jlong)result.cdn_provider};
  jlongArray output = (*env)->NewLongArray(env, 4);
  if (output == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, output, 0, 4, values);
  return output;
}

JNIEXPORT jstring JNICALL
Java_io_steamcontent_sdk_NativeBindings_streamCurrentCdnHost(JNIEnv* env, jobject instance,
                                                              jlong handle) {
  (void)instance;
  if (handle <= 0) {
    throw_argument(env, "stream handle must be positive");
    return NULL;
  }
  uint8_t buffer[254] = {0};
  size_t length = 0;
  sc_status status = sc_stream_current_cdn_host((sc_stream_handle)handle, buffer,
                                                 sizeof(buffer) - 1, &length);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  if (length == 0) return NULL;
  if (length >= sizeof(buffer)) {
    throw_argument(env, "CDN hostname exceeds the supported length");
    return NULL;
  }
  buffer[length] = 0;
  return (*env)->NewStringUTF(env, (const char*)buffer);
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

/* The Workshop reads (ADR 0029). Every call validates its own handles and ordinals, maps a typed status to the
   same IllegalArgumentException/IllegalStateException split the rest of the frame uses, and answers NULL (or
   zero) only after the exception is pending. */

/* Copies a caller-supplied ordinal array into native memory. A null or empty array is "no filter", and a
   present one that cannot be read throws and answers zero so the caller's cleanup path runs. */
static int copy_ordinals(JNIEnv* env, jintArray values, uint32_t** out_values, uint32_t* out_count) {
  *out_values = NULL;
  *out_count = 0;
  if (values == NULL) return 1;
  jsize length = (*env)->GetArrayLength(env, values);
  if (length <= 0) return 1;
  uint32_t* buffer = malloc((size_t)length * sizeof(uint32_t));
  if (buffer == NULL) {
    throw_exception(env, "java/lang/OutOfMemoryError", "workshop content-type list");
    return 0;
  }
  (*env)->GetIntArrayRegion(env, values, 0, length, (jint*)buffer);
  if ((*env)->ExceptionCheck(env)) {
    free(buffer);
    return 0;
  }
  *out_values = buffer;
  *out_count = (uint32_t)length;
  return 1;
}

/* Copies a caller-supplied byte array into native memory, so the SDK borrows it only for the call. */
static int copy_borrowed_bytes(JNIEnv* env, jbyteArray bytes, jbyte** out_bytes, size_t* out_length,
                               const char* label) {
  *out_bytes = NULL;
  *out_length = 0;
  if (bytes == NULL) return 1;
  jsize length = (*env)->GetArrayLength(env, bytes);
  if (length <= 0) return 1;
  jbyte* buffer = malloc((size_t)length);
  if (buffer == NULL) {
    throw_exception(env, "java/lang/OutOfMemoryError", label);
    return 0;
  }
  (*env)->GetByteArrayRegion(env, bytes, 0, length, buffer);
  if ((*env)->ExceptionCheck(env)) {
    free(buffer);
    return 0;
  }
  *out_bytes = buffer;
  *out_length = (size_t)length;
  return 1;
}

/* Writes one comment to an item's public thread (ADR 0033). The body is copied out of its Java array for the
   call only, so no array stays pinned and nothing is retained afterwards. */
JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopPostComment(JNIEnv* env, jobject instance,
                                                            jlong engine, jlong item_id,
                                                            jlong owner_id, jbyteArray text) {
  (void)instance;
  if (engine <= 0 || item_id <= 0 || owner_id <= 0) {
    throw_argument(env, "a workshop comment needs a positive engine, item, and thread owner");
    return;
  }
  jbyte* body = NULL;
  size_t body_length = 0;
  if (!copy_borrowed_bytes(env, text, &body, &body_length, "workshop comment text")) return;
  sc_status status = sc_workshop_post_comment((sc_engine_handle)engine, (uint64_t)item_id,
                                              (uint64_t)owner_id, (const uint8_t*)body,
                                              body_length);
  free(body);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

/* Copies one Java tag array into a table, from `offset`, stamping every entry with its half of the filter.
   Each tag is copied out of its Java array, so no array stays pinned across the native call. A null tag entry
   is a caller error rather than an empty tag. */
static int copy_tag_array(JNIEnv* env, jobjectArray tags, uint32_t exclude,
                          sc_workshop_search_tag* table, uint8_t** values, uint32_t offset,
                          uint32_t* out_written) {
  *out_written = 0;
  if (tags == NULL) return 1;
  jsize count = (*env)->GetArrayLength(env, tags);
  if (count <= 0) return 1;
  for (jsize index = 0; index < count; index++) {
    jbyteArray tag = (jbyteArray)(*env)->GetObjectArrayElement(env, tags, index);
    if ((*env)->ExceptionCheck(env)) return 0;
    if (tag == NULL) {
      throw_argument(env, "a workshop tag must not be null");
      return 0;
    }
    jsize length = (*env)->GetArrayLength(env, tag);
    uint8_t* value = NULL;
    if (length > 0) {
      value = malloc((size_t)length);
      if (value == NULL) {
        (*env)->DeleteLocalRef(env, tag);
        throw_exception(env, "java/lang/OutOfMemoryError", "workshop tag value");
        return 0;
      }
      (*env)->GetByteArrayRegion(env, tag, 0, length, (jbyte*)value);
      if ((*env)->ExceptionCheck(env)) {
        (*env)->DeleteLocalRef(env, tag);
        return 0;
      }
    }
    uint32_t slot = offset + (uint32_t)index;
    values[slot] = value;
    table[slot].struct_size = (uint32_t)sizeof(sc_workshop_search_tag);
    table[slot].exclude = exclude;
    table[slot].value = value;
    table[slot].value_length = (size_t)length;
    (*env)->DeleteLocalRef(env, tag);
  }
  *out_written = (uint32_t)count;
  return 1;
}

/* Builds the tag table a search request borrows: the tags it asks for first, then the tags it excludes, each
   stamped so the library reads the half the caller meant. */
static int copy_tags(JNIEnv* env, jobjectArray tags, jobjectArray excluded_tags,
                     sc_workshop_search_tag** out_table, uint8_t*** out_values, uint32_t* out_count) {
  *out_table = NULL;
  *out_values = NULL;
  *out_count = 0;
  uint32_t wanted = (tags == NULL) ? 0 : (uint32_t)(*env)->GetArrayLength(env, tags);
  uint32_t excluded =
      (excluded_tags == NULL) ? 0 : (uint32_t)(*env)->GetArrayLength(env, excluded_tags);
  uint32_t total = wanted + excluded;
  if (total == 0) return 1;
  sc_workshop_search_tag* table = calloc((size_t)total, sizeof(*table));
  uint8_t** values = calloc((size_t)total, sizeof(*values));
  if (table == NULL || values == NULL) {
    free(table);
    free(values);
    throw_exception(env, "java/lang/OutOfMemoryError", "workshop tag list");
    return 0;
  }
  *out_table = table;
  *out_values = values;
  *out_count = total;
  uint32_t written = 0;
  if (!copy_tag_array(env, tags, 0, table, values, 0, &written)) return 0;
  if (!copy_tag_array(env, excluded_tags, 1, table, values, wanted, &written)) return 0;
  return 1;
}

/* Builds the tag-group table a search request borrows. Every group's tags live in one flat table the groups
   point into, so the whole set is freed in one pass; a group is an alternative list, so its entries always ask
   for their tag rather than excluding it. */
static int copy_tag_groups(JNIEnv* env, jobjectArray groups, sc_workshop_tag_group** out_groups,
                           sc_workshop_search_tag** out_tags, uint8_t*** out_values,
                           uint32_t* out_group_count, uint32_t* out_tag_count) {
  *out_groups = NULL;
  *out_tags = NULL;
  *out_values = NULL;
  *out_group_count = 0;
  *out_tag_count = 0;
  if (groups == NULL) return 1;
  jsize group_count = (*env)->GetArrayLength(env, groups);
  if (group_count <= 0) return 1;
  uint32_t total_tags = 0;
  for (jsize index = 0; index < group_count; index++) {
    jobjectArray group = (jobjectArray)(*env)->GetObjectArrayElement(env, groups, index);
    if ((*env)->ExceptionCheck(env)) return 0;
    if (group == NULL) continue;
    jsize size = (*env)->GetArrayLength(env, group);
    if (size > 0) total_tags += (uint32_t)size;
    (*env)->DeleteLocalRef(env, group);
  }
  sc_workshop_tag_group* table = calloc((size_t)group_count, sizeof(*table));
  sc_workshop_search_tag* tags = NULL;
  uint8_t** values = NULL;
  if (total_tags > 0) {
    tags = calloc((size_t)total_tags, sizeof(*tags));
    values = calloc((size_t)total_tags, sizeof(*values));
  }
  if (table == NULL || (total_tags > 0 && (tags == NULL || values == NULL))) {
    free(table);
    free(tags);
    free(values);
    throw_exception(env, "java/lang/OutOfMemoryError", "workshop tag groups");
    return 0;
  }
  *out_groups = table;
  *out_tags = tags;
  *out_values = values;
  *out_group_count = (uint32_t)group_count;
  *out_tag_count = total_tags;
  uint32_t offset = 0;
  for (jsize index = 0; index < group_count; index++) {
    jobjectArray group = (jobjectArray)(*env)->GetObjectArrayElement(env, groups, index);
    if ((*env)->ExceptionCheck(env)) return 0;
    uint32_t written = 0;
    if (group != NULL) {
      if (!copy_tag_array(env, group, 0, tags, values, offset, &written)) return 0;
      (*env)->DeleteLocalRef(env, group);
    }
    table[index].struct_size = (uint32_t)sizeof(sc_workshop_tag_group);
    table[index].tags = (written == 0) ? NULL : (tags + offset);
    table[index].tag_count = written;
    offset += written;
  }
  return 1;
}

/* Releases everything the search inputs allocated, including a partially built request: every output is
   initialised before the loop that can fail, so one call covers the success and the failure path. */
static void release_search_inputs(uint32_t* ordinals, jbyte* text, sc_workshop_search_tag* table,
                                  uint8_t** tag_values, uint32_t tag_count,
                                  sc_workshop_tag_group* groups,
                                  sc_workshop_search_tag* group_tags, uint8_t** group_values,
                                  uint32_t group_tag_count) {
  if (tag_values != NULL) {
    for (uint32_t index = 0; index < tag_count; index++) free(tag_values[index]);
    free(tag_values);
  }
  if (group_values != NULL) {
    for (uint32_t index = 0; index < group_tag_count; index++) free(group_values[index]);
    free(group_values);
  }
  free(group_tags);
  free(groups);
  free(table);
  free(text);
  free(ordinals);
}

/* The five slots every Workshop field read answers with. */
static jlongArray field_value_array(JNIEnv* env, const sc_workshop_field_value* value) {
  jlong values[5] = {(jlong)value->state,  (jlong)value->source, (jlong)value->detail,
                     (jlong)value->value,  (jlong)value->length};
  jlongArray result = (*env)->NewLongArray(env, 5);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 5, values);
  return result;
}

/* Which text copy a measured read goes through, Workshop and player alike. These calls share the frame's
   two-pass rule, so the measure/allocate/copy path is written once. The two tag copies take the tag index in
   the ordinal slot and, for a page item, the item index in the index slot. */
enum text_copy_kind {
  TEXT_COPY_RESULT,
  TEXT_COPY_PAGE_SUMMARY,
  TEXT_COPY_PAGE_COMMENT,
  TEXT_COPY_RESULT_TAG,
  TEXT_COPY_PAGE_TAG,
  TEXT_COPY_PLAYER_PROFILE,
};

static sc_status text_copy_call(enum text_copy_kind kind, uint64_t handle, uint32_t index,
                                uint32_t field_ordinal, uint8_t* buffer, size_t capacity,
                                uint64_t* out_length) {
  switch (kind) {
    case TEXT_COPY_RESULT:
      return sc_workshop_text_copy(handle, field_ordinal, buffer, capacity, out_length);
    case TEXT_COPY_PAGE_SUMMARY:
      return sc_workshop_page_text_copy(handle, index, field_ordinal, buffer, capacity, out_length);
    case TEXT_COPY_RESULT_TAG:
      return sc_workshop_result_tag_text_copy(handle, field_ordinal, buffer, capacity, out_length);
    case TEXT_COPY_PAGE_TAG:
      return sc_workshop_page_tag_text_copy(handle, index, field_ordinal, buffer, capacity,
                                            out_length);
    case TEXT_COPY_PLAYER_PROFILE:
      return sc_player_profile_text_copy(handle, index, field_ordinal, buffer, capacity, out_length);
    default:
      return sc_workshop_page_comment_text_copy(handle, index, field_ordinal, buffer, capacity,
                                                out_length);
  }
}

/* Copies one Workshop text field through the ABI's two-pass rule. The measure pass answers
   SC_STATUS_INVALID_ARGUMENT with the byte length for a present field, SC_STATUS_OK with a zero length for an
   absent or empty one, and SC_STATUS_INVALID_ARGUMENT with a zero length for a caller error - the caller's
   ordinal or index rather than a length - so that last case is thrown instead of copied as empty. */
static jbyteArray copy_text(JNIEnv* env, enum text_copy_kind kind, uint64_t handle, uint32_t index,
                            uint32_t field_ordinal) {
  uint64_t length = 0;
  sc_status status = text_copy_call(kind, handle, index, field_ordinal, NULL, 0, &length);
  if (status == SC_STATUS_OK) {
    return (*env)->NewByteArray(env, 0);
  }
  if (status != SC_STATUS_INVALID_ARGUMENT) {
    throw_status(env, status);
    return NULL;
  }
  if (length == 0) {
    throw_status(env, status);
    return NULL;
  }
  if (length > (uint64_t)INT32_MAX) {
    throw_exception(env, "java/lang/IllegalStateException", "workshop text field is too large");
    return NULL;
  }
  jbyteArray result = (*env)->NewByteArray(env, (jsize)length);
  if (result == NULL) return NULL;
  jbyte* buffer = (*env)->GetByteArrayElements(env, result, NULL);
  if (buffer == NULL) return NULL;
  uint64_t written = 0;
  status =
      text_copy_call(kind, handle, index, field_ordinal, (uint8_t*)buffer, (size_t)length, &written);
  if (status != SC_STATUS_OK) {
    (*env)->ReleaseByteArrayElements(env, result, buffer, JNI_ABORT);
    throw_status(env, status);
    return NULL;
  }
  (*env)->ReleaseByteArrayElements(env, result, buffer, 0);
  return result;
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopDetails(JNIEnv* env, jobject instance, jlong engine,
                                                        jlong item_id) {
  (void)instance;
  if (engine <= 0 || item_id <= 0) {
    throw_argument(env, "a workshop details read needs a positive engine and item");
    return 0;
  }
  uint64_t result = 0;
  sc_status status = sc_workshop_details((sc_engine_handle)engine, (uint64_t)item_id, &result);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)result;
}

/* Resolves many item identities through one native/provider request. Five longs per input carry item, status,
   handle, service-result presence, and service result; positions are never reordered. */
JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopDetailsMany(JNIEnv* env, jobject instance, jlong engine,
                                                            jlongArray item_ids) {
  (void)instance;
  if (engine <= 0 || item_ids == NULL) {
    throw_argument(env, "a workshop multi-details read needs a positive engine and identities");
    return NULL;
  }
  jsize count = (*env)->GetArrayLength(env, item_ids);
  if (count <= 0 || count > 16) {
    throw_argument(env, "workshop multi-details count is outside 1..16");
    return NULL;
  }
  uint64_t ids[16] = {0};
  (*env)->GetLongArrayRegion(env, item_ids, 0, count, (jlong*)ids);
  if ((*env)->ExceptionCheck(env)) return NULL;
  sc_workshop_details_result outputs[16] = {0};
  for (jsize index = 0; index < count; index++) outputs[index].struct_size = sizeof(outputs[index]);
  sc_status status = sc_workshop_details_many((sc_engine_handle)engine, ids, (uint32_t)count, outputs,
                                               sizeof(outputs[0]));
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong flat[16 * 5] = {0};
  for (jsize index = 0; index < count; index++) {
    flat[index * 5] = (jlong)outputs[index].item_id;
    flat[index * 5 + 1] = (jlong)outputs[index].status;
    flat[index * 5 + 2] = (jlong)outputs[index].result;
    flat[index * 5 + 3] = (jlong)outputs[index].service_result_present;
    flat[index * 5 + 4] = (jlong)outputs[index].service_result;
  }
  jlongArray result = (*env)->NewLongArray(env, count * 5);
  if (result == NULL) {
    for (jsize index = 0; index < count; index++) {
      if (outputs[index].result != 0) sc_workshop_result_release(outputs[index].result);
    }
    return NULL;
  }
  (*env)->SetLongArrayRegion(env, result, 0, count * 5, flat);
  if ((*env)->ExceptionCheck(env)) {
    for (jsize index = 0; index < count; index++) {
      if (outputs[index].result != 0) sc_workshop_result_release(outputs[index].result);
    }
    (*env)->DeleteLocalRef(env, result);
    return NULL;
  }
  return result;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopDetailsManyInApp(JNIEnv* env, jobject instance,
                                                                  jlong engine, jlongArray item_ids,
                                                                  jlong app_id) {
  (void)instance;
  if (engine <= 0 || item_ids == NULL || app_id <= 0 || (uint64_t)app_id > UINT32_MAX) {
    throw_argument(env, "a scoped workshop multi-details read needs a positive engine, app, and identities");
    return NULL;
  }
  jsize count = (*env)->GetArrayLength(env, item_ids);
  if (count <= 0 || count > 16) {
    throw_argument(env, "workshop multi-details count is outside 1..16");
    return NULL;
  }
  uint64_t ids[16] = {0};
  (*env)->GetLongArrayRegion(env, item_ids, 0, count, (jlong*)ids);
  if ((*env)->ExceptionCheck(env)) return NULL;
  sc_workshop_details_result outputs[16] = {0};
  for (jsize index = 0; index < count; index++) outputs[index].struct_size = sizeof(outputs[index]);
  sc_status status = sc_workshop_details_many_in_app((sc_engine_handle)engine, ids, (uint32_t)count,
                                                      (uint64_t)app_id, outputs, sizeof(outputs[0]));
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong flat[16 * 5] = {0};
  for (jsize index = 0; index < count; index++) {
    flat[index * 5] = (jlong)outputs[index].item_id;
    flat[index * 5 + 1] = (jlong)outputs[index].status;
    flat[index * 5 + 2] = (jlong)outputs[index].result;
    flat[index * 5 + 3] = (jlong)outputs[index].service_result_present;
    flat[index * 5 + 4] = (jlong)outputs[index].service_result;
  }
  jlongArray result = (*env)->NewLongArray(env, count * 5);
  if (result == NULL) {
    for (jsize index = 0; index < count; index++)
      if (outputs[index].result != 0) sc_workshop_result_release(outputs[index].result);
    return NULL;
  }
  (*env)->SetLongArrayRegion(env, result, 0, count * 5, flat);
  if ((*env)->ExceptionCheck(env)) {
    for (jsize index = 0; index < count; index++)
      if (outputs[index].result != 0) sc_workshop_result_release(outputs[index].result);
    (*env)->DeleteLocalRef(env, result);
    return NULL;
  }
  return result;
}

/* Resolves one item scoped to the App it belongs to. The service answers a details read within an App, so this
   is the form a caller that knows the App uses; the unscoped `workshopDetails` stays for a caller that does
   not. Both answer the same handle. */
JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopDetailsInApp(JNIEnv* env, jobject instance, jlong engine,
                                                             jlong item_id, jlong app_id) {
  (void)instance;
  if (engine <= 0 || item_id <= 0 || app_id <= 0 || (uint64_t)app_id > UINT32_MAX) {
    throw_argument(env, "a workshop details read needs a positive engine, item, and app");
    return 0;
  }
  uint64_t result = 0;
  sc_status status = sc_workshop_details_in_app((sc_engine_handle)engine, (uint64_t)item_id,
                                                (uint64_t)app_id, &result);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)result;
}

/* Resolves one item to the content identity a download accepts (ADR 0026). The three identity rows are
   flattened into state/source/detail triples in the struct's own order, so the Kotlin layer reads one flat
   answer and rebuilds the rows. The C ABI writes the stage and rows for a refusal as well as a resolution, but
   a Kotlin caller reads a refusal as a thrown typed failure, so NULL is answered after the exception. */
JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopResolve(JNIEnv* env, jobject instance, jlong engine,
                                                        jlong item_id, jlong app_id,
                                                        jlong content_manifest_id) {
  (void)instance;
  if (engine <= 0 || item_id <= 0 || app_id < 0 || (uint64_t)app_id > UINT32_MAX ||
      (content_manifest_id != 0 && app_id == 0)) {
    throw_argument(env, "a workshop resolution needs a positive engine and item");
    return NULL;
  }
  sc_workshop_resolve_request request = {0};
  request.struct_size = (uint32_t)sizeof(request);
  request.app_id = (uint32_t)app_id;
  request.item_id = (uint64_t)item_id;
  request.content_manifest_id = (uint64_t)content_manifest_id;
  sc_workshop_resolve_response response = {0};
  response.struct_size = (uint32_t)sizeof(response);
  sc_status status =
      sc_workshop_resolve((sc_engine_handle)engine, &request, &response);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  const sc_workshop_field* rows[3] = {&response.app, &response.depot, &response.manifest};
  jlong values[15] = {(jlong)response.item_id, (jlong)response.app_id, (jlong)response.depot_id,
                      (jlong)response.manifest_id, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0};
  for (int index = 0; index < 3; index++) {
    values[4 + index * 3] = (jlong)rows[index]->state;
    values[5 + index * 3] = (jlong)rows[index]->source;
    values[6 + index * 3] = (jlong)rows[index]->detail;
  }
  values[13] = (jlong)response.stage;
  values[14] = (jlong)response.source;
  jlongArray result = (*env)->NewLongArray(env, 15);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 15, values);
  return result;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopResultField(JNIEnv* env, jobject instance,
                                                            jlong result, jint field_ordinal) {
  (void)instance;
  if (result <= 0 || field_ordinal <= 0) {
    throw_argument(env, "a workshop field read needs a positive result and ordinal");
    return NULL;
  }
  sc_workshop_field_value value = {0};
  value.struct_size = (uint32_t)sizeof(value);
  sc_status status = sc_workshop_field_read((uint64_t)result, (uint32_t)field_ordinal, &value);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  return field_value_array(env, &value);
}

JNIEXPORT jbyteArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopResultTextCopy(JNIEnv* env, jobject instance,
                                                               jlong result, jint field_ordinal) {
  (void)instance;
  if (result <= 0 || field_ordinal <= 0) {
    throw_argument(env, "a workshop text copy needs a positive result and ordinal");
    return NULL;
  }
  return copy_text(env, TEXT_COPY_RESULT, (uint64_t)result, 0, (uint32_t)field_ordinal);
}

/* A collection's children are read from the same details result handle, so no second handle kind is opened. */
JNIEXPORT jint JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopResultChildCount(JNIEnv* env, jobject instance,
                                                                 jlong result) {
  (void)instance;
  if (result <= 0) {
    throw_argument(env, "workshop result handle must be positive");
    return -1;
  }
  uint32_t count = 0;
  sc_status status = sc_workshop_result_child_count((uint64_t)result, &count);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return -1;
  }
  return (jint)count;
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopResultChildRead(JNIEnv* env, jobject instance,
                                                                jlong result, jint index) {
  (void)instance;
  if (result <= 0 || index < 0) {
    throw_argument(env, "a workshop child read needs a positive result and index");
    return 0;
  }
  uint64_t child = 0;
  sc_status status =
      sc_workshop_result_child_read((uint64_t)result, (uint32_t)index, &child);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)child;
}

JNIEXPORT jbyteArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopResultTagTextCopy(JNIEnv* env, jobject instance,
                                                                  jlong result, jint tag_index) {
  (void)instance;
  if (result <= 0 || tag_index < 0) {
    throw_argument(env, "a workshop tag text copy needs a positive result and index");
    return NULL;
  }
  return copy_text(env, TEXT_COPY_RESULT_TAG, (uint64_t)result, 0, (uint32_t)tag_index);
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopResultRelease(JNIEnv* env, jobject instance,
                                                              jlong result) {
  (void)instance;
  if (result <= 0) {
    throw_argument(env, "workshop result handle must be positive");
    return;
  }
  sc_status status = sc_workshop_result_release((uint64_t)result);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopSearch(
    JNIEnv* env, jobject instance, jlong engine, jlong app_id, jint sort, jint trend_window,
    jint page_size, jint page_offset, jintArray content_types, jbyteArray query_text,
    jobjectArray tags, jobjectArray excluded_tags, jlong created_after, jlong created_before,
    jint language, jobjectArray tag_groups) {
  (void)instance;
  if (engine <= 0 || app_id < 0 || app_id > (jlong)UINT32_MAX || page_size <= 0 ||
      page_offset < 0) {
    throw_argument(env, "invalid workshop search arguments");
    return 0;
  }
  uint32_t* ordinals = NULL;
  uint32_t ordinal_count = 0;
  jbyte* text = NULL;
  size_t text_length = 0;
  sc_workshop_search_tag* tag_table = NULL;
  uint8_t** tag_values = NULL;
  uint32_t tag_count = 0;
  sc_workshop_tag_group* group_table = NULL;
  sc_workshop_search_tag* group_tags = NULL;
  uint8_t** group_values = NULL;
  uint32_t group_count = 0;
  uint32_t group_tag_count = 0;
  jlong page = 0;
  if (created_after < 0 || created_before < 0 || created_after > (jlong)UINT32_MAX ||
      created_before > (jlong)UINT32_MAX) {
    throw_argument(env, "a workshop search window is out of range");
    goto cleanup;
  }
  if (!copy_ordinals(env, content_types, &ordinals, &ordinal_count)) goto cleanup;
  if (!copy_borrowed_bytes(env, query_text, &text, &text_length, "workshop query text")) goto cleanup;
  if (!copy_tags(env, tags, excluded_tags, &tag_table, &tag_values, &tag_count)) goto cleanup;
  if (!copy_tag_groups(env, tag_groups, &group_table, &group_tags, &group_values, &group_count,
                       &group_tag_count)) {
    goto cleanup;
  }
  {
    sc_workshop_search_request request = {0};
    request.struct_size = (uint32_t)sizeof(request);
    request.app_id = (uint32_t)app_id;
    request.sort = (uint32_t)sort;
    request.trend_window = (uint32_t)trend_window;
    request.page_size = (uint32_t)page_size;
    request.page_offset = (uint32_t)page_offset;
    request.content_types = ordinals;
    request.content_type_count = ordinal_count;
    request.query_text = (const uint8_t*)text;
    request.query_text_length = text_length;
    request.tags = tag_table;
    request.tag_count = tag_count;
    request.created_after = (uint32_t)created_after;
    request.created_before = (uint32_t)created_before;
    request.language = (int32_t)language;
    request.tag_groups = group_table;
    request.tag_group_count = group_count;
    uint64_t handle = 0;
    sc_status status = sc_workshop_search((sc_engine_handle)engine, &request, &handle);
    if (status != SC_STATUS_OK) {
      throw_status(env, status);
      goto cleanup;
    }
    page = (jlong)handle;
  }
cleanup:
  release_search_inputs(ordinals, text, tag_table, tag_values, tag_count, group_table, group_tags,
                        group_values, group_tag_count);
  return page;
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopAuthorItems(JNIEnv* env, jobject instance,
                                                            jlong engine, jlong author_id,
                                                            jint page_size, jint page_offset,
                                                            jintArray content_types) {
  (void)instance;
  if (engine <= 0 || author_id <= 0 || page_size <= 0 || page_offset < 0) {
    throw_argument(env, "invalid workshop author read arguments");
    return 0;
  }
  uint32_t* ordinals = NULL;
  uint32_t ordinal_count = 0;
  if (!copy_ordinals(env, content_types, &ordinals, &ordinal_count)) {
    release_search_inputs(ordinals, NULL, NULL, NULL, 0, NULL, NULL, NULL, 0);
    return 0;
  }
  sc_workshop_author_request request = {0};
  request.struct_size = (uint32_t)sizeof(request);
  request.author_id = (uint64_t)author_id;
  request.page_size = (uint32_t)page_size;
  request.page_offset = (uint32_t)page_offset;
  request.content_types = ordinals;
  request.content_type_count = ordinal_count;
  uint64_t handle = 0;
  sc_status status = sc_workshop_author_items((sc_engine_handle)engine, &request, &handle);
  release_search_inputs(ordinals, NULL, NULL, NULL, 0, NULL, NULL, NULL, 0);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)handle;
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopPersonalItems(JNIEnv* env, jobject instance,
                                                              jlong engine, jlong account_id,
                                                              jint list, jint page_size,
                                                              jint page_offset, jlong app_id, jint sort) {
  (void)instance;
  if (engine <= 0 || account_id <= 0 || page_size <= 0 || page_offset < 0 || app_id < 0 ||
      (uint64_t)app_id > UINT32_MAX || sort < SC_WORKSHOP_PERSONAL_SORT_DEFAULT ||
      sort > SC_WORKSHOP_PERSONAL_SORT_CREATED_DESC) {
    throw_argument(env, "invalid workshop personal read arguments");
    return 0;
  }
  sc_workshop_personal_request request = {0};
  request.struct_size = (uint32_t)sizeof(request);
  request.account_id = (uint64_t)account_id;
  request.list = (uint32_t)list;
  request.page_size = (uint32_t)page_size;
  request.page_offset = (uint32_t)page_offset;
  request.app_id = (uint32_t)app_id;
  request.sort = (uint32_t)sort;
  uint64_t handle = 0;
  sc_status status = sc_workshop_personal_items((sc_engine_handle)engine, &request, &handle);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)handle;
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopComments(JNIEnv* env, jobject instance,
                                                         jlong engine, jlong item_id, jint sort,
                                                         jint page_size, jint page_offset) {
  (void)instance;
  if (engine <= 0 || item_id <= 0 || page_size <= 0 || page_offset < 0) {
    throw_argument(env, "invalid workshop comments read arguments");
    return 0;
  }
  sc_workshop_comments_request request = {0};
  request.struct_size = (uint32_t)sizeof(request);
  request.item_id = (uint64_t)item_id;
  request.sort = (uint32_t)sort;
  request.page_size = (uint32_t)page_size;
  request.page_offset = (uint32_t)page_offset;
  uint64_t handle = 0;
  sc_status status = sc_workshop_comments((sc_engine_handle)engine, &request, &handle);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)handle;
}

JNIEXPORT jint JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopPageSize(JNIEnv* env, jobject instance, jlong page) {
  (void)instance;
  if (page <= 0) {
    throw_argument(env, "workshop page handle must be positive");
    return -1;
  }
  uint32_t count = 0;
  sc_status status = sc_workshop_page_size((uint64_t)page, &count);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return -1;
  }
  return (jint)count;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopPageState(JNIEnv* env, jobject instance,
                                                          jlong page) {
  (void)instance;
  if (page <= 0) {
    throw_argument(env, "workshop page handle must be positive");
    return NULL;
  }
  sc_workshop_search_page state = {0};
  state.struct_size = (uint32_t)sizeof(state);
  sc_status status = sc_workshop_page_state((uint64_t)page, &state);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong values[3] = {(jlong)state.next_offset, (jlong)state.total, (jlong)state.source};
  jlongArray result = (*env)->NewLongArray(env, 3);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 3, values);
  return result;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopPageField(JNIEnv* env, jobject instance, jlong page,
                                                          jint index, jint field_ordinal) {
  (void)instance;
  if (page <= 0 || index < 0 || field_ordinal <= 0) {
    throw_argument(env, "a workshop page field read needs a positive page and ordinal");
    return NULL;
  }
  sc_workshop_field_value value = {0};
  value.struct_size = (uint32_t)sizeof(value);
  sc_status status =
      sc_workshop_page_field_read((uint64_t)page, (uint32_t)index, (uint32_t)field_ordinal, &value);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  return field_value_array(env, &value);
}

JNIEXPORT jbyteArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopPageTextCopy(JNIEnv* env, jobject instance,
                                                             jlong page, jint index,
                                                             jint field_ordinal) {
  (void)instance;
  if (page <= 0 || index < 0 || field_ordinal <= 0) {
    throw_argument(env, "a workshop page text copy needs a positive page and ordinal");
    return NULL;
  }
  return copy_text(env, TEXT_COPY_PAGE_SUMMARY, (uint64_t)page, (uint32_t)index,
                   (uint32_t)field_ordinal);
}

JNIEXPORT jbyteArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopPageTagTextCopy(JNIEnv* env, jobject instance,
                                                                jlong page, jint index,
                                                                jint tag_index) {
  (void)instance;
  if (page <= 0 || index < 0 || tag_index < 0) {
    throw_argument(env, "a workshop page tag text copy needs a positive page and indices");
    return NULL;
  }
  return copy_text(env, TEXT_COPY_PAGE_TAG, (uint64_t)page, (uint32_t)index, (uint32_t)tag_index);
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopPageCommentField(JNIEnv* env, jobject instance,
                                                                 jlong page, jint index,
                                                                 jint field_ordinal) {
  (void)instance;
  if (page <= 0 || index < 0 || field_ordinal <= 0) {
    throw_argument(env, "a workshop comment field read needs a positive page and ordinal");
    return NULL;
  }
  sc_workshop_field_value value = {0};
  value.struct_size = (uint32_t)sizeof(value);
  sc_status status = sc_workshop_page_comment_field_read((uint64_t)page, (uint32_t)index,
                                                         (uint32_t)field_ordinal, &value);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  return field_value_array(env, &value);
}

JNIEXPORT jbyteArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopPageCommentTextCopy(JNIEnv* env, jobject instance,
                                                                    jlong page, jint index,
                                                                    jint field_ordinal) {
  (void)instance;
  if (page <= 0 || index < 0 || field_ordinal <= 0) {
    throw_argument(env, "a workshop comment text copy needs a positive page and ordinal");
    return NULL;
  }
  return copy_text(env, TEXT_COPY_PAGE_COMMENT, (uint64_t)page, (uint32_t)index,
                   (uint32_t)field_ordinal);
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_workshopPageRelease(JNIEnv* env, jobject instance,
                                                            jlong page) {
  (void)instance;
  if (page <= 0) {
    throw_argument(env, "workshop page handle must be positive");
    return;
  }
  sc_status status = sc_workshop_page_release((uint64_t)page);
  if (status != SC_STATUS_OK) throw_status(env, status);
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
Java_io_steamcontent_sdk_NativeBindings_streamUpdateDemand(JNIEnv* env, jobject instance, jlong handle,
                                                           jlong position, jlong buffered_bytes,
                                                           jlong throughput_bytes_per_second,
                                                           jlong bitrate_bits_per_second,
                                                           jboolean rebuffered) {
  (void)instance;
  if (handle <= 0 || position < 0 || buffered_bytes < 0 || throughput_bytes_per_second < 0 ||
      bitrate_bits_per_second <= 0) {
    throw_argument(env, "stream demand byte values must be non-negative and bitrate positive");
    return;
  }
  sc_stream_demand demand = {0};
  demand.struct_size = (uint32_t)sizeof(demand);
  demand.position = (uint64_t)position;
  demand.buffered_bytes = (uint64_t)buffered_bytes;
  demand.throughput_bytes_per_second = (uint64_t)throughput_bytes_per_second;
  demand.bitrate_bits_per_second = (uint64_t)bitrate_bits_per_second;
  demand.rebuffered = rebuffered ? 1U : 0U;
  sc_status status = sc_stream_update_demand((sc_stream_handle)handle, &demand);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_streamSeek(JNIEnv* env, jobject instance, jlong handle,
                                                   jlong position) {
  (void)instance;
  if (handle <= 0 || position < 0) {
    throw_argument(env, "stream seek needs a positive handle and non-negative position");
    return 0;
  }
  uint64_t generation = 0;
  sc_status status = sc_stream_seek((sc_stream_handle)handle, (uint64_t)position, &generation);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)generation;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_streamBufferSnapshot(JNIEnv* env, jobject instance,
                                                             jlong handle) {
  (void)instance;
  if (handle <= 0) {
    throw_argument(env, "stream handle must be positive");
    return NULL;
  }
  sc_stream_buffer_snapshot snapshot = {0};
  snapshot.struct_size = (uint32_t)sizeof(snapshot);
  sc_status status = sc_stream_get_buffer_snapshot((sc_stream_handle)handle, &snapshot);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong values[8] = {(jlong)snapshot.position,       (jlong)snapshot.target_bytes,
                     (jlong)snapshot.prefetch_offset, (jlong)snapshot.prefetch_bytes,
                     (jlong)snapshot.generation,     (jlong)snapshot.cached_bytes,
                     (jlong)snapshot.cancelled,      (jlong)snapshot.contiguous_cached_bytes};
  jlongArray result = (*env)->NewLongArray(env, 8);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 8, values);
  return result;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_streamTelemetry(JNIEnv* env, jobject instance, jlong handle) {
  (void)instance;
  if (handle <= 0) { throw_argument(env, "stream handle must be positive"); return NULL; }
  sc_stream_telemetry telemetry = {0}; telemetry.struct_size = (uint32_t)sizeof(telemetry);
  sc_status status = sc_stream_get_telemetry((sc_stream_handle)handle, &telemetry);
  if (status != SC_STATUS_OK) { throw_status(env, status); return NULL; }
  jlong values[21] = {(jlong)telemetry.fetch_started, (jlong)telemetry.fetch_completed,
    (jlong)telemetry.fetch_failed, (jlong)telemetry.deduplicated, (jlong)telemetry.foreground_waits,
    (jlong)telemetry.stale_completions, (jlong)telemetry.fetch_micros, (jlong)telemetry.queue_micros,
    (jlong)telemetry.lock_micros, (jlong)telemetry.decode_micros, (jlong)telemetry.cache_hits,
    (jlong)telemetry.cache_misses, (jlong)telemetry.cache_evictions,
    (jlong)telemetry.foreground_fetch_started, (jlong)telemetry.foreground_fetch_completed,
    (jlong)telemetry.foreground_fetch_failed, (jlong)telemetry.foreground_fetch_micros,
    (jlong)telemetry.foreground_decode_micros, (jlong)telemetry.cancelled_requests,
    (jlong)telemetry.cancelled_bytes, (jlong)telemetry.foreground_reused};
  jlongArray result = (*env)->NewLongArray(env, 21); if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 21, values); return result;
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_streamCancelDemand(JNIEnv* env, jobject instance,
                                                           jlong handle) {
  (void)instance;
  if (handle <= 0) {
    throw_argument(env, "stream handle must be positive");
    return;
  }
  sc_status status = sc_stream_cancel_demand((sc_stream_handle)handle);
  if (status != SC_STATUS_OK) throw_status(env, status);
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

/* The five slots one manifest file row carries, in the order the Kotlin binding reads them. */
static jlongArray manifest_file_row_array(JNIEnv* env, const sc_manifest_file_row* row) {
  jlong values[5] = {(jlong)row->state, (jlong)row->flags, (jlong)row->size,
                     (jlong)row->chunk_count, (jlong)row->struct_size};
  jlongArray result = (*env)->NewLongArray(env, 5);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 5, values);
  return result;
}

/* Copies one manifest file path through the ABI's two-pass rule. This family's measure pass answers
   SC_STATUS_BUFFER_TOO_SMALL with the required length, so a zero-length measure means the caller's index was
   outside the list and is thrown rather than copied as empty. */
static jbyteArray manifest_path_copy(JNIEnv* env, uint64_t list, uint32_t index) {
  uint64_t length = 0;
  sc_status status = sc_manifest_file_path_copy(list, index, NULL, 0, &length);
  if (status == SC_STATUS_OK) {
    return (*env)->NewByteArray(env, 0);
  }
  if (status != SC_STATUS_BUFFER_TOO_SMALL) {
    throw_status(env, status);
    return NULL;
  }
  if (length == 0 || length > (uint64_t)INT32_MAX) {
    throw_exception(env, "java/lang/IllegalStateException", "manifest file path is unusable");
    return NULL;
  }
  jbyteArray result = (*env)->NewByteArray(env, (jsize)length);
  if (result == NULL) return NULL;
  jbyte* buffer = (*env)->GetByteArrayElements(env, result, NULL);
  if (buffer == NULL) return NULL;
  uint64_t written = 0;
  status = sc_manifest_file_path_copy(list, index, (uint8_t*)buffer, (size_t)length, &written);
  if (status != SC_STATUS_OK) {
    (*env)->ReleaseByteArrayElements(env, result, buffer, JNI_ABORT);
    throw_status(env, status);
    return NULL;
  }
  (*env)->ReleaseByteArrayElements(env, result, buffer, 0);
  return result;
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_manifestFilesOpen(JNIEnv* env, jobject instance, jlong engine,
                                                          jlong app_id, jlong depot_id,
                                                          jlong manifest_id) {
  (void)instance;
  if (engine <= 0 || app_id <= 0 || depot_id <= 0) {
    throw_argument(env, "a manifest file list needs a positive engine, app, and depot");
    return 0;
  }
  sc_manifest_files_request request = {0};
  request.struct_size = (uint32_t)sizeof(request);
  request.app_id = (uint64_t)app_id;
  request.depot_id = (uint64_t)depot_id;
  request.manifest_id = (uint64_t)manifest_id;
  sc_manifest_list_handle list = 0;
  sc_status status = sc_manifest_files_open((sc_engine_handle)engine, &request, &list);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)list;
}

JNIEXPORT jint JNICALL
Java_io_steamcontent_sdk_NativeBindings_manifestFilesCount(JNIEnv* env, jobject instance, jlong list) {
  (void)instance;
  if (list <= 0) {
    throw_argument(env, "manifest list handle must be positive");
    return 0;
  }
  uint32_t count = 0;
  sc_status status = sc_manifest_files_count((sc_manifest_list_handle)list, &count);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jint)count;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_manifestFileRead(JNIEnv* env, jobject instance, jlong list,
                                                         jint index) {
  (void)instance;
  if (list <= 0 || index < 0) {
    throw_argument(env, "a manifest file read needs a positive list and a non-negative index");
    return NULL;
  }
  sc_manifest_file_row row = {0};
  row.struct_size = (uint32_t)sizeof(row);
  sc_status status = sc_manifest_file_read((sc_manifest_list_handle)list, (uint32_t)index, &row);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  return manifest_file_row_array(env, &row);
}

JNIEXPORT jbyteArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_manifestFilePathCopy(JNIEnv* env, jobject instance,
                                                             jlong list, jint index) {
  (void)instance;
  if (list <= 0 || index < 0) {
    throw_argument(env, "a manifest path copy needs a positive list and a non-negative index");
    return NULL;
  }
  return manifest_path_copy(env, (uint64_t)list, (uint32_t)index);
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_manifestFilesRelease(JNIEnv* env, jobject instance,
                                                             jlong list) {
  (void)instance;
  if (list <= 0) {
    throw_argument(env, "manifest list handle must be positive");
    return;
  }
  sc_status status = sc_manifest_files_release((sc_manifest_list_handle)list);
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
  /* Match sc_depot::DecodeLimits::default before allocating on the managed heap. */
  if ((uint32_t)uncompressed_length > UINT32_C(268435456)) {
    throw_argument(env, "uncompressed length exceeds the chunk decode limit");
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
  jbyte* key_bytes = NULL;
  size_t key_copy_length = 0;
  if (!copy_secret_bytes(env, key, &key_bytes, &key_copy_length, "chunk key")) {
    if (data != NULL) (*env)->ReleaseByteArrayElements(env, encrypted, data, JNI_ABORT);
    return NULL;
  }

  jbyteArray destination = (*env)->NewByteArray(env, uncompressed_length);
  if (destination == NULL) {
    secure_free(key_bytes, key_copy_length);
    if (data != NULL) (*env)->ReleaseByteArrayElements(env, encrypted, data, JNI_ABORT);
    return NULL;
  }
  jbyte* output = uncompressed_length == 0 ? NULL : (*env)->GetByteArrayElements(env, destination, NULL);
  if (uncompressed_length != 0 && output == NULL) {
    secure_free(key_bytes, key_copy_length);
    if (data != NULL) (*env)->ReleaseByteArrayElements(env, encrypted, data, JNI_ABORT);
    return NULL;
  }

  size_t written = 0;
  sc_status status =
      sc_chunk_decode((const uint8_t*)data, (size_t)length, (const uint8_t*)key_bytes,
                      (size_t)key_length, (uint32_t)expected_checksum,
                      (uint32_t)uncompressed_length, (uint8_t*)output,
                      (size_t)uncompressed_length, &written);

  secure_free(key_bytes, key_copy_length);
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

/* The signed-in account's SteamID64 as an identifier, or 0 when nobody is signed in. The value is account
   data, not a credential: no token is read or returned by this bridge. */
JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionAccountId(JNIEnv* env, jobject instance,
                                                          jlong session) {
  (void)instance;
  if (session <= 0) {
    throw_argument(env, "session handle must be positive");
    return 0;
  }
  uint64_t account_id = 0;
  sc_status status = sc_session_account_id((sc_session_handle)session, &account_id);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)account_id;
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
  jbyte* account_bytes = NULL;
  jbyte* password_bytes = NULL;
  size_t account_length = 0;
  size_t password_length = 0;
  if (!copy_secret_bytes(env, account, &account_bytes, &account_length, "account logon name")) return;
  if (!copy_secret_bytes(env, password, &password_bytes, &password_length, "account logon password")) {
    secure_free(account_bytes, account_length);
    return;
  }
  sc_status status = sc_session_begin_account_logon(
      (sc_session_handle)session, (const uint8_t*)account_bytes, account_length,
      (const uint8_t*)password_bytes, password_length);
  secure_free(password_bytes, password_length);
  secure_free(account_bytes, account_length);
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
  jbyte* id_bytes = NULL;
  jbyte* answer_bytes = NULL;
  size_t id_length = 0;
  size_t answer_length = 0;
  if (!copy_secret_bytes(env, challenge_id, &id_bytes, &id_length, "challenge id")) return;
  if (!copy_secret_bytes(env, answer, &answer_bytes, &answer_length, "challenge answer")) {
    secure_free(id_bytes, id_length);
    return;
  }
  sc_status status = sc_session_respond_to_challenge(
      (sc_session_handle)session, (const uint8_t*)id_bytes, id_length,
      (const uint8_t*)answer_bytes, answer_length);
  secure_free(answer_bytes, answer_length);
  secure_free(id_bytes, id_length);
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
  jbyte* account_bytes = NULL;
  jbyte* token_bytes = NULL;
  size_t account_length = 0;
  size_t token_length = 0;
  if (!copy_secret_bytes(env, account, &account_bytes, &account_length, "restore account name")) return;
  if (!copy_secret_bytes(env, token, &token_bytes, &token_length, "refresh token")) {
    secure_free(account_bytes, account_length);
    return;
  }
  sc_status status = sc_session_restore((sc_session_handle)session, (const uint8_t*)account_bytes,
                                        account_length, (const uint8_t*)token_bytes,
                                        token_length);
  secure_free(token_bytes, token_length);
  secure_free(account_bytes, account_length);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

JNIEXPORT jbyteArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionRefreshToken(JNIEnv* env, jobject instance,
                                                            jlong session) {
  (void)instance;
  size_t length = 0;
  /* The first pass asks for the length only: a null buffer with zero capacity is the measure pass. */
  sc_status status = sc_session_refresh_token((sc_session_handle)session, NULL, 0, &length);
  if (status == SC_STATUS_NO_EVENT) {
    /* Nothing was retained, which is a reading rather than a failure: the caller gets null, not an empty
       array, so "no token" and "an empty token" can never be confused. */
    return NULL;
  }
  if (status != SC_STATUS_BUFFER_TOO_SMALL || length == 0) {
    throw_status(env, status);
    return NULL;
  }
  if (length > (size_t)INT32_MAX) {
    throw_exception(env, "java/lang/IllegalStateException", "refresh token is too large");
    return NULL;
  }
  const size_t capacity = length;
  uint8_t* bytes = malloc(capacity);
  if (bytes == NULL) {
    throw_exception(env, "java/lang/OutOfMemoryError", "refresh token copy");
    return NULL;
  }
  status = sc_session_refresh_token((sc_session_handle)session, bytes, capacity, &length);
  if (status != SC_STATUS_OK || length > capacity) {
    secure_free(bytes, capacity);
    if (status == SC_STATUS_OK) {
      throw_exception(env, "java/lang/IllegalStateException", "refresh token length changed while copying");
    } else {
      throw_status(env, status);
    }
    return NULL;
  }
  jbyteArray result = (*env)->NewByteArray(env, (jsize)length);
  if (result == NULL) {
    secure_free(bytes, capacity);
    return NULL;
  }
  (*env)->SetByteArrayRegion(env, result, 0, (jsize)length, (const jbyte*)bytes);
  secure_free(bytes, capacity);
  if ((*env)->ExceptionCheck(env)) return NULL;
  return result;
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

/* One host-scheduled maintenance step. The SDK runs no background loop, so without this call an idle
   connection is left to be closed by the peer and a dead one is never noticed. */
JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionMaintain(JNIEnv* env, jobject instance, jlong session,
                                                         jboolean auto_reconnect) {
  (void)instance;
  if (session <= 0) {
    throw_argument(env, "session handle must be positive");
    return NULL;
  }
  sc_session_maintenance_result maintenance = {0};
  maintenance.struct_size = (uint32_t)sizeof(maintenance);
  sc_status status = sc_session_maintain((sc_session_handle)session, auto_reconnect ? 1u : 0u,
                                          &maintenance);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong values[5] = {(jlong)maintenance.step, (jlong)maintenance.replayable_requests,
                     (jlong)maintenance.abandoned_requests, (jlong)maintenance.service_result,
                     (jlong)maintenance.service_result_present};
  jlongArray result = (*env)->NewLongArray(env, 5);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 5, values);
  return result;
}

/* Drains whatever the peer already sent. An idle link reports the idle outcome and is left untouched. */
JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionPump(JNIEnv* env, jobject instance, jlong session) {
  (void)instance;
  if (session <= 0) {
    throw_argument(env, "session handle must be positive");
    return NULL;
  }
  sc_session_pump_result pump = {0};
  pump.struct_size = (uint32_t)sizeof(pump);
  sc_status status = sc_session_pump((sc_session_handle)session, &pump);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong values[2] = {(jlong)pump.outcome, (jlong)pump.messages};
  jlongArray result = (*env)->NewLongArray(env, 2);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 2, values);
  return result;
}

/* Re-establishes the session from the retained token. Nothing is re-sent automatically. */
JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionReconnect(JNIEnv* env, jobject instance,
                                                          jlong session) {
  (void)instance;
  if (session <= 0) {
    throw_argument(env, "session handle must be positive");
    return NULL;
  }
  sc_session_reconnect_result reconnect = {0};
  reconnect.struct_size = (uint32_t)sizeof(reconnect);
  sc_status status = sc_session_reconnect((sc_session_handle)session, &reconnect);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong values[3] = {(jlong)reconnect.replayable_requests, (jlong)reconnect.abandoned_requests,
                     (jlong)reconnect.failure_ordinal};
  jlongArray result = (*env)->NewLongArray(env, 3);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 3, values);
  return result;
}

/* Every confirmation the pending logon challenge allows, as a bitmask; 0 means none is pending. The set is
   the service's answer for the account, so the caller offers exactly these. */
JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionGuardChoices(JNIEnv* env, jobject instance,
                                                             jlong session) {
  (void)instance;
  if (session <= 0) {
    throw_argument(env, "session handle must be positive");
    return 0;
  }
  uint64_t choices = 0;
  sc_status status = sc_session_guard_choices((sc_session_handle)session, &choices);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)choices;
}

/* Selects which of the reported confirmations this logon uses. The session publishes its challenge again
   with the selection, so the caller re-renders from what it asked for. */
JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_sessionChooseGuard(JNIEnv* env, jobject instance, jlong session,
                                                            jint choice) {
  (void)instance;
  if (session <= 0) {
    throw_argument(env, "session handle must be positive");
    return;
  }
  sc_status status = sc_session_choose_guard((sc_session_handle)session, (uint32_t)choice);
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
    jbyteArray cm_proxy_authorization, jbyteArray device_seed,
    jbyteArray cdn_proxy_authorization) {
  (void)instance;
  if (event_capacity <= 0) {
    throw_argument(env, "eventCapacity must be positive");
    return 0;
  }
  /* Native-owned copies prevent JNI from exposing caller-array storage for proxy credentials or the device
     seed. One bounded wipe/free loop covers successful creation and every partial-copy failure. */
  jbyteArray buffers[8] = {trust_roots_pem, cm_candidates, storage_root, cdn_proxy, cm_proxy,
                           cm_proxy_authorization, device_seed, cdn_proxy_authorization};
  const char* labels[8] = {"trust roots", "CM candidates", "storage root", "CDN proxy", "CM proxy",
                           "CM proxy authorization", "device seed", "CDN proxy authorization"};
  jbyte* pinned[8] = {NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL};
  size_t lengths[8] = {0, 0, 0, 0, 0, 0, 0, 0};
  for (int index = 0; index < 8; index++) {
    if (!copy_secret_bytes(env, buffers[index], &pinned[index], &lengths[index], labels[index])) {
      for (int release = 0; release < index; release++) secure_free(pinned[release], lengths[release]);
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
  settings.device_seed = (const uint8_t*)pinned[6];
  settings.device_seed_length = (size_t)lengths[6];
  settings.cdn_proxy_authorization = (const uint8_t*)pinned[7];
  settings.cdn_proxy_authorization_length = (size_t)lengths[7];
  sc_engine_handle engine = 0;
  sc_status status = sc_engine_create_with_settings(&settings, &engine);
  for (int index = 0; index < 8; index++) secure_free(pinned[index], lengths[index]);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)engine;
}

JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_downloadStart(JNIEnv* env, jobject instance, jlong engine,
                                                       jlong app_id, jlong depot_id,
                                                       jlong manifest_id, jbyteArray destination,
                                                       jint chunk_concurrency) {
  (void)instance;
  if (engine <= 0 || app_id <= 0 || depot_id <= 0 || chunk_concurrency < 0) {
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
  request.chunk_concurrency = (uint32_t)chunk_concurrency;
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
  jlong values[12] = {
      (jlong)status_snapshot.state,          (jlong)status_snapshot.network_bytes,
      (jlong)status_snapshot.decoded_bytes,  (jlong)status_snapshot.written_bytes,
      (jlong)status_snapshot.committed_bytes, (jlong)status_snapshot.cache_bytes,
      (jlong)status_snapshot.duplicate_bytes, (jlong)status_snapshot.total_decoded_bytes,
      (jlong)status_snapshot.error_ordinal,   (jlong)status_snapshot.revision,
      (jlong)status_snapshot.network_bytes_per_second,
      (jlong)status_snapshot.first_content_received};
  jlongArray result = (*env)->NewLongArray(env, 12);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 12, values);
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

/* The player family (ADR 0032): the two readings the Workshop family cannot answer. Each call validates its
   own handles and indices, maps a typed status to the same IllegalArgumentException/IllegalStateException
   split the rest of the frame uses, and answers NULL (or zero) only after the exception is pending. */

/* The five slots one player profile field read answers with. */
static jlongArray player_field_value_array(JNIEnv* env, const sc_player_field_value* value) {
  jlong values[5] = {(jlong)value->state,  (jlong)value->source, (jlong)value->detail,
                     (jlong)value->value,  (jlong)value->length};
  jlongArray result = (*env)->NewLongArray(env, 5);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 5, values);
  return result;
}

/* Copies a caller-supplied account-id array into native memory, so the SDK borrows it only for the call. A
   profile read always needs at least one non-zero account, so a null or empty array is left for the ABI to
   refuse rather than treated as "no filter" the way the Workshop content-type list is. */
static int copy_account_ids(JNIEnv* env, jlongArray values, uint64_t** out_values, size_t* out_count) {
  *out_values = NULL;
  *out_count = 0;
  if (values == NULL) return 1;
  jsize length = (*env)->GetArrayLength(env, values);
  if (length <= 0) return 1;
  uint64_t* buffer = malloc((size_t)length * sizeof(uint64_t));
  if (buffer == NULL) {
    throw_exception(env, "java/lang/OutOfMemoryError", "player account id list");
    return 0;
  }
  (*env)->GetLongArrayRegion(env, values, 0, length, (jlong*)buffer);
  if ((*env)->ExceptionCheck(env)) {
    free(buffer);
    return 0;
  }
  *out_values = buffer;
  *out_count = (size_t)length;
  return 1;
}

/* Resolves a bounded set of account ids into a profile handle. An engine without a player plane answers
   SC_STATUS_UNSUPPORTED, which the shim maps to the same IllegalStateException the Workshop family uses. */
JNIEXPORT jlong JNICALL
Java_io_steamcontent_sdk_NativeBindings_playerProfilesOpen(JNIEnv* env, jobject instance, jlong engine,
                                                           jlongArray account_ids) {
  (void)instance;
  if (engine <= 0) {
    throw_argument(env, "a player profile read needs a positive engine");
    return 0;
  }
  uint64_t* accounts = NULL;
  size_t account_count = 0;
  if (!copy_account_ids(env, account_ids, &accounts, &account_count)) return 0;
  sc_player_profiles_handle handle = 0;
  sc_status status =
      sc_player_profiles_open((sc_engine_handle)engine, accounts, account_count, &handle);
  free(accounts);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return 0;
  }
  return (jlong)handle;
}

JNIEXPORT jint JNICALL
Java_io_steamcontent_sdk_NativeBindings_playerProfilesCount(JNIEnv* env, jobject instance, jlong handle) {
  (void)instance;
  if (handle <= 0) {
    throw_argument(env, "player profiles handle must be positive");
    return -1;
  }
  uint32_t count = 0;
  sc_status status = sc_player_profiles_count((sc_player_profiles_handle)handle, &count);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return -1;
  }
  return (jint)count;
}

JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_playerProfileField(JNIEnv* env, jobject instance, jlong handle,
                                                           jint index, jint ordinal) {
  (void)instance;
  if (handle <= 0 || index < 0 || ordinal <= 0) {
    throw_argument(env, "a player profile field read needs a positive handle and ordinal");
    return NULL;
  }
  sc_player_field_value value = {0};
  value.struct_size = (uint32_t)sizeof(value);
  sc_status status = sc_player_profile_field_read((sc_player_profiles_handle)handle, (uint32_t)index,
                                                  (uint32_t)ordinal, &value);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  return player_field_value_array(env, &value);
}

JNIEXPORT jbyteArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_playerProfileTextCopy(JNIEnv* env, jobject instance,
                                                              jlong handle, jint index, jint ordinal) {
  (void)instance;
  if (handle <= 0 || index < 0 || ordinal <= 0) {
    throw_argument(env, "a player profile text copy needs a positive handle and ordinal");
    return NULL;
  }
  return copy_text(env, TEXT_COPY_PLAYER_PROFILE, (uint64_t)handle, (uint32_t)index,
                   (uint32_t)ordinal);
}

JNIEXPORT void JNICALL
Java_io_steamcontent_sdk_NativeBindings_playerProfilesRelease(JNIEnv* env, jobject instance,
                                                              jlong handle) {
  (void)instance;
  if (handle <= 0) {
    throw_argument(env, "player profiles handle must be positive");
    return;
  }
  sc_status status = sc_player_profiles_release((sc_player_profiles_handle)handle);
  if (status != SC_STATUS_OK) throw_status(env, status);
}

/* Reads one App's playtime for the signed-in account into the five slots the Kotlin binding reads: app,
   present, forever minutes, two-week minutes, and the last-played instant. `present` is separate from the
   counters so "no record" stays distinct from "played zero minutes". */
JNIEXPORT jlongArray JNICALL
Java_io_steamcontent_sdk_NativeBindings_playerPlaytime(JNIEnv* env, jobject instance, jlong engine,
                                                       jlong app_id) {
  (void)instance;
  if (engine <= 0 || app_id <= 0) {
    throw_argument(env, "a player playtime read needs a positive engine and app");
    return NULL;
  }
  sc_player_playtime_row row = {0};
  row.struct_size = (uint32_t)sizeof(row);
  sc_status status = sc_player_playtime_read((sc_engine_handle)engine, (uint64_t)app_id, &row);
  if (status != SC_STATUS_OK) {
    throw_status(env, status);
    return NULL;
  }
  jlong values[5] = {(jlong)row.app_id, (jlong)row.present, (jlong)row.playtime_forever_minutes,
                     (jlong)row.playtime_2weeks_minutes, (jlong)row.last_played_unix_seconds};
  jlongArray result = (*env)->NewLongArray(env, 5);
  if (result == NULL) return NULL;
  (*env)->SetLongArrayRegion(env, result, 0, 5, values);
  return result;
}
