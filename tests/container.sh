#!/usr/bin/env bash
# Drive the production image and an HTTP fixture over loopback in a private network namespace.
set -euo pipefail
cd "$(dirname "$0")/.."
runtime="${CONTAINER_RUNTIME:-docker}"
driver=docker.io/library/python:3.13-slim-bookworm@sha256:e7eb637a371cde6969075753238611dfda78dc9eeea4b5790708ebf4f1addee7
work=$(mktemp -d)
plugin=
cleanup() {
    if [[ -n "$plugin" ]]; then
        "$runtime" rm --force "$plugin" >/dev/null
    fi
    rm -f "$work/key" "$work/image"
    rmdir "$work"
}
trap cleanup EXIT
"$runtime" build --iidfile "$work/image" -f Dockerfile .
echo "Production test image: $(cat "$work/image")"
openssl rand -hex 24 > "$work/key"
chmod 0444 "$work/key"
mount="$work/key:/run/secrets/indexer:ro"
plugin=$("$runtime" run -d --network none --read-only --cap-drop ALL \
    -e NEWZNAB_ENDPOINT=http://127.0.0.1:9696/gateway/2/api \
    -e NEWZNAB_API_KEY_FILE=file:///run/secrets/indexer \
    -e NEWZNAB_MAX_PAYLOAD_BYTES=1024 \
    -v "$mount" "$(cat "$work/image")")
exercise() {
    "$runtime" run --rm --network "container:$plugin" --read-only --cap-drop ALL \
        --user 65532:65532 -v "$mount" -v "$PWD/tests:/tests:ro" \
        "$driver" python -B /tests/wire.py "$@"
}
check_logs() {
    if "$runtime" logs "$plugin" 2>&1 | grep -F -f "$work/key" >/dev/null; then
        echo "Credential leak in plugin logs" >&2
        exit 1
    fi
}
exercise
check_logs
# Rotate the mounted file in place to prove that startup reads the new credential.
chmod 0644 "$work/key"
openssl rand -hex 24 > "$work/key"
chmod 0444 "$work/key"
"$runtime" restart "$plugin" >/dev/null
exercise --after-restart
check_logs
