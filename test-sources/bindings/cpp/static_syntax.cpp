#include "sc/steam_content.h"

#include <type_traits>

static_assert(!std::is_copy_constructible_v<sc::engine>);
static_assert(std::is_nothrow_move_constructible_v<sc::engine>);
static_assert(std::is_nothrow_move_assignable_v<sc::engine>);
static_assert(!std::is_copy_constructible_v<sc::task>);
static_assert(std::is_nothrow_move_constructible_v<sc::task>);
static_assert(std::is_nothrow_move_assignable_v<sc::task>);
static_assert(!std::is_copy_constructible_v<sc::preview_stream>);
static_assert(std::is_nothrow_move_constructible_v<sc::preview_stream>);
static_assert(std::is_nothrow_move_assignable_v<sc::preview_stream>);

int main() {
  sc_engine_options options{};
  auto engine = sc::engine::create(&options);
  auto task = engine.create_task();
  const std::uint8_t bytes[] = {1, 2, 3};
  auto stream = sc::preview_stream::create(bytes, sizeof(bytes));
  return engine && task && stream ? 0 : 1;
}
