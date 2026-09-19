#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:${PATH}"

command -v dotnet >/dev/null
cargo build -p sc-content-ffi --offline --locked

project="test-sources/bindings/dotnet/RuntimeConformance/RuntimeConformance.csproj"
dotnet restore "${project}" --packages "${PWD}/target/dotnet-packages"
dotnet build "${project}" --configuration Release --no-restore
LD_LIBRARY_PATH="${PWD}/target/debug${LD_LIBRARY_PATH:+:${LD_LIBRARY_PATH}}" \
  dotnet run --project "${project}" --configuration Release --no-build
