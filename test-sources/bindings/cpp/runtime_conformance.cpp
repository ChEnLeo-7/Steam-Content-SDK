#include "sc/steam_content.h"

#include <algorithm>
#include <array>
#include <cstdint>
#include <exception>
#include <iostream>
#include <string_view>
#include <utility>

namespace {

constexpr std::uint32_t kTaskCreated = 1;
constexpr std::uint32_t kTaskCancelled = 2;
constexpr std::uint32_t kTaskClosed = 3;
constexpr std::uint32_t kEngineClosed = 7;

[[noreturn]] void fail(std::string_view message) {
  throw std::runtime_error(std::string(message));
}

void require(bool condition, std::string_view message) {
  if (!condition) fail(message);
}

sc_event expect_event(const sc::engine& engine, std::uint32_t kind, std::uint64_t id) {
  const sc_event event = engine.poll_event();
  require(event.kind == kind, "unexpected event kind");
  require(event.id == id, "unexpected event id");
  require(event.value == 0, "unexpected event value");
  return event;
}

void test_copy_text_accepts_buffer_too_small_queries() {
  int calls = 0;
  const std::string text = sc::copy_text(
      [&](std::uint8_t* out, std::size_t capacity, std::size_t* length) -> sc_status {
        ++calls;
        *length = 5;
        if (capacity < *length) return SC_STATUS_BUFFER_TOO_SMALL;
        const std::array<std::uint8_t, 5> value{'h', 'e', 'l', 'l', 'o'};
        std::copy(value.begin(), value.end(), out);
        return SC_STATUS_OK;
      });
  require(text == "hello", "two-pass text helper rejected BUFFER_TOO_SMALL");
  require(calls == 2, "two-pass text helper used an unexpected number of calls");
}

void test_status_error() {
  try {
    sc::check(sc_engine_start(UINT64_C(0xffffffffffffffff)));
    fail("invalid handle did not throw");
  } catch (const sc::status_error& error) {
    require(error.status() == SC_STATUS_INVALID_HANDLE, "exception lost native status");
    require(std::string_view(error.what()) == "invalid engine handle",
            "exception did not preserve sanitized native error");
  }
}

void test_engine_and_task_lifecycle() {
  sc_engine_options options{8};
  auto original = sc::engine::create(&options);
  require(original.state() == 0, "new engine was not created");
  original.start();
  require(original.state() == 1, "engine did not enter running state");

  const sc_engine_handle raw_engine = original.get();
  auto moved_engine = std::move(original);
  sc::engine engine;
  engine = std::move(moved_engine);
  require(!original && !moved_engine && engine.get() == raw_engine,
          "engine moves did not transfer ownership");

  auto original_task = engine.create_task();
  const sc_task_handle raw_task = original_task.get();
  const sc_event created = engine.poll_event();
  require(created.kind == kTaskCreated, "task creation event was not emitted");
  require(created.id != 0, "task event id was zero");

  auto moved_task = std::move(original_task);
  sc::task task;
  task = std::move(moved_task);
  require(!original_task && !moved_task && task.get() == raw_task,
          "task moves did not transfer ownership");
  task.cancel();
  task.cancel();
  expect_event(engine, kTaskCancelled, created.id);
  task.reset();
  expect_event(engine, kTaskClosed, created.id);
  require(sc_task_release(raw_task) == SC_STATUS_INVALID_HANDLE,
          "task double release was not rejected");

  engine.close();
  engine.close();
  require(engine.state() == 3, "engine did not enter closed state");
  expect_event(engine, kEngineClosed, 0);
  engine.reset();
  require(sc_engine_release(raw_engine) == SC_STATUS_INVALID_HANDLE,
          "engine double release was not rejected");
}

void test_caller_owned_stream() {
  const std::array<std::uint8_t, 6> input{'a', 'b', 'c', 'd', 'e', 'f'};
  auto original = sc::preview_stream::create(input.data(), input.size());
  const sc_stream_handle raw_stream = original.get();
  auto moved_stream = std::move(original);
  sc::preview_stream stream;
  stream = std::move(moved_stream);
  require(!original && !moved_stream && stream.get() == raw_stream,
          "stream moves did not transfer ownership");

  std::array<std::uint8_t, 4> output{};
  require(stream.read(1, output.data(), output.size()) == output.size(),
          "stream returned an unexpected byte count");
  require(output == std::array<std::uint8_t, 4>{'b', 'c', 'd', 'e'},
          "stream did not write into the caller-owned buffer");
  require(stream.read(input.size(), output.data(), output.size()) == 0,
          "EOF did not return zero bytes");
  require(stream.read(0, nullptr, 0) == 0, "zero-capacity read failed");

  stream.close();
  stream.close();
  try {
    (void)stream.read(0, output.data(), 1);
    fail("closed stream remained readable");
  } catch (const sc::status_error& error) {
    require(error.status() == SC_STATUS_CLOSED, "closed read returned the wrong status");
  }
  stream.reset();
  require(sc_stream_release(raw_stream) == SC_STATUS_INVALID_HANDLE,
          "stream double release was not rejected");

  auto cancelled = sc::preview_stream::create(input.data(), input.size());
  cancelled.cancel();
  cancelled.cancel();
  try {
    (void)cancelled.read(0, output.data(), 1);
    fail("cancelled stream remained readable");
  } catch (const sc::status_error& error) {
    require(error.status() == SC_STATUS_CLOSED, "cancelled read returned the wrong status");
  }
}

}  // namespace

int main() {
  try {
    sc_version version{};
    sc::check(sc_abi_version(&version));
    require(version.major == 0, "unexpected ABI major version");
    test_copy_text_accepts_buffer_too_small_queries();
    test_status_error();
    test_engine_and_task_lifecycle();
    test_caller_owned_stream();
    return 0;
  } catch (const std::exception& error) {
    std::cerr << "C++ conformance failure: " << error.what() << '\n';
    return 1;
  }
}
