#include "sc/steam_content.h"

#include <cstdint>

int main() {
  sc::engine engine = sc::engine::create();
  engine.start();
  const auto state = engine.state();
  if (state != 1) return 1;

  const std::uint8_t input[] = {'o', 'k'};
  auto stream = sc::preview_stream::create(input, sizeof(input));
  std::uint8_t output[2] = {};
  if (stream.read(0, output, sizeof(output)) != sizeof(output)) return 2;
  if (output[0] != 'o' || output[1] != 'k') return 3;
  return 0;
}
