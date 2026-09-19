#!/usr/bin/env bash
set -euo pipefail

root_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${root_dir}"
export PATH="/root/.cargo/bin:${PATH}"

command -v cargo >/dev/null
command -v node >/dev/null
command -v dotnet >/dev/null
command -v javac >/dev/null
command -v unzip >/dev/null
cc_path="$(command -v cc)"
cpp_path="$(command -v c++)"

printf '%s\n' '== producer and existing binding checks =='
./scripts/check-c.sh
./scripts/check-cpp.sh
./scripts/check-dotnet.sh
./scripts/check-node.sh
./scripts/check-android-aar.sh

build_dir="${root_dir}/target/bindings-clean"
native_dir="${build_dir}/native"
mkdir -p "${native_dir}" "${build_dir}/bin" "${build_dir}/dotnet"
cp "${root_dir}/target/debug/libsc_content_ffi.so" "${native_dir}/"

printf '%s\n' '== clean consumer checks (producer toolchains hidden) =='
consumer_path="${build_dir}/bin"
for tool in node dotnet javac java unzip readelf sh as ld mkdir ln; do
  tool_path="$(command -v "${tool}")"
  ln -sf "${tool_path}" "${consumer_path}/${tool}"
done
export PATH="${consumer_path}"
for tool in cargo rustc cc c++; do
  if command -v "${tool}" >/dev/null 2>&1; then
    printf 'consumer PATH unexpectedly exposes %s\n' "${tool}" >&2
    exit 1
  fi
done

c_consumer="${build_dir}/c-consumer"
"${cc_path}" -std=c11 -Wall -Wextra -Werror \
  -I "${root_dir}/bindings/cpp/include" \
  "${root_dir}/test-sources/bindings/clean-samples/c/c_consumer.c" \
  -L "${native_dir}" -lsc_content_ffi -Wl,-rpath,"${native_dir}" -o "${c_consumer}"
"${c_consumer}"

cpp_consumer="${build_dir}/cpp-consumer"
"${cpp_path}" -std=c++20 -Wall -Wextra -Werror -pedantic \
  -I "${root_dir}/bindings/cpp/include" \
  "${root_dir}/test-sources/bindings/clean-samples/cpp/cpp_consumer.cpp" \
  -L "${native_dir}" -lsc_content_ffi -Wl,-rpath,"${native_dir}" -o "${cpp_consumer}"
"${cpp_consumer}"

dotnet_project="${root_dir}/test-sources/bindings/clean-samples/dotnet/Consumer/Consumer.csproj"
dotnet restore "${dotnet_project}" --packages "${build_dir}/dotnet-packages" --ignore-failed-sources
dotnet build "${dotnet_project}" --configuration Release --no-restore
LD_LIBRARY_PATH="${native_dir}${LD_LIBRARY_PATH:+:${LD_LIBRARY_PATH}}" \
  dotnet run --project "${dotnet_project}" --configuration Release --no-build

node_modules="${build_dir}/node/node_modules/@sc"
mkdir -p "${node_modules}"
ln -sfn "${root_dir}/bindings/node" "${node_modules}/steam-content"
NODE_PATH="${build_dir}/node/node_modules" \
SC_CONTENT_NODE_ADDON="${root_dir}/target/node-conformance/sc_content_node.node" \
  node "${root_dir}/test-sources/bindings/clean-samples/node/consumer.js"

aar="${root_dir}/target/build/android-aar/gradle/outputs/aar/sc-content-android-preview-release.aar"
java_dir="${build_dir}/java"
mkdir -p "${java_dir}/classes"
unzip -p "${aar}" classes.jar > "${java_dir}/classes.jar"
javac -cp "${java_dir}/classes.jar" -d "${java_dir}/classes" \
  "${root_dir}/test-sources/bindings/clean-samples/java/JavaConsumer.java"

printf '%s\n' 'SC_BINDINGS_CLEAN_CONSUMERS_OK'
printf '%s\n' 'SC_BINDINGS_PREVIEW_ONLY: C/C++, .NET, Node, and Java consume current local preview artifacts; Java is compile-only and no package is published or supported.'
