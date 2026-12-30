#!/bin/sh
# Run from any directory. RATCHET_BIN may point to a prebuilt binary.
set -eu
cd "$(dirname "$0")/.."
if [ -z "${RATCHET_BIN:-}" ]; then
    cargo build --locked --quiet --target-dir target
    RATCHET_BIN=target/debug/ratchet
fi
mkdir -p target
work=$(mktemp -d target/demo.XXXXXXXX)
trap 'rm -rf "$work"' EXIT

expect_unsafe() {
    if "$RATCHET_BIN" "$@"; then
        echo "Expected an unsafe result" >&2
        exit 1
    else
        result=$?
        [ "$result" -eq 1 ] || exit "$result"
    fi
}

echo 'A reversible rollout'
"$RATCHET_BIN" check examples/safe.json
printf '\nThe old worker rejects a new value\n'
expect_unsafe check examples/blocked.json
printf '\nBoth readers accept the snapshot\n'
for codec in old new; do
    "$RATCHET_BIN" probe examples/telemetry.json examples/snapshot.json --codec "$codec" --read-only
done
printf '\nThe old writer discards two keys\n'
expect_unsafe probe examples/telemetry.json examples/snapshot.json --codec old --json
expect_unsafe check examples/telemetry.json --json > "$work/failure.json"
"$RATCHET_BIN" replay examples/telemetry.json "$work/failure.json"
printf '\n'
"$RATCHET_BIN" check examples/telemetry.json --rollback bridge
"$RATCHET_BIN" generate examples/telemetry.json --out "$work/codecs"
python3 -B "$work/codecs/test_codecs.py"
