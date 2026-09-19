#!/usr/bin/env bash
set -euo pipefail

# Scan source-controlled text candidates for credential-shaped material without treating ordinary
# documentation words such as "token" or "password" as a finding. Build outputs are excluded.
pattern='-----BEGIN (RSA |EC |OPENSSH )?PRIVATE KEY-----|steamLoginSecure[[:space:]]*=|refresh_token[[:space:]]*:[[:space:]]*[A-Za-z0-9._~%+/-]{20,}|Bearer[[:space:]]+[A-Za-z0-9._~-]{24,}|https?://[^[:space:]]+[?&](token|auth|key)=[A-Za-z0-9._~%+-]{20,}'
if command -v rg >/dev/null 2>&1; then
  rg --hidden --glob '!.git/**' --glob '!target/**' --glob '!bindings/dotnet/obj/**' \
    --glob '!bindings/dotnet/bin/**' -n -e "${pattern}" .
  found=$?
else
  set +e
  grep -R -n -E \
    --exclude-dir=.git --exclude-dir=target --exclude-dir=obj --exclude-dir=bin \
    -- "${pattern}" .
  found=$?
  set -e
fi
if [ "${found}" -eq 0 ]; then
  printf '%s\n' 'secret-shaped material detected' >&2
  exit 1
fi
if [ "${found}" -gt 1 ]; then
  printf '%s\n' 'secret scan could not complete' >&2
  exit "${found}"
fi
