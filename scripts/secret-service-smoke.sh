#!/usr/bin/env bash
# Secret Service key smoke. Run inside a D-Bus session, e.g.
#   dbus-run-session -- bash scripts/secret-service-smoke.sh
# Requires gnome-keyring and a release build.
set -euo pipefail

: "${DATA_DIR:?DATA_DIR is required}"

gnome-keyring-daemon --components=secrets --daemonize --unlock <<< "${MEMBRIDGE_KEYRING_PASSWORD:-membridge-ci}"

export MEMBRIDGE_KEY_BACKEND=secret-service
target/release/membridged init --data-dir "$DATA_DIR"
target/release/membridged key-status --data-dir "$DATA_DIR" | tee "$DATA_DIR/key-status.txt"
grep -q 'key backend: secret-service' "$DATA_DIR/key-status.txt"

# Reopening must read the same keyring secret instead of creating a new key.
target/release/membridged init --data-dir "$DATA_DIR"

# Recovery export and restore must round-trip through Secret Service.
RECOVERY="$(mktemp)"
rm -f "$RECOVERY"
target/release/membridged key-export-recovery --data-dir "$DATA_DIR" --out "$RECOVERY"
target/release/membridged key-restore-recovery --data-dir "$DATA_DIR" --from "$RECOVERY" --force
rm -f "$RECOVERY"
target/release/membridged doctor --data-dir "$DATA_DIR" > "$DATA_DIR/doctor.json"
grep -q '"ok": true' "$DATA_DIR/doctor.json"
grep -q 'secret-service' "$DATA_DIR/doctor.json"

target/release/membridged serve --data-dir "$DATA_DIR" --port 47194 --no-worker &
PID=$!
trap 'kill "$PID" 2>/dev/null || true' EXIT
for _ in $(seq 1 100); do
  [ -f "$DATA_DIR/session.token" ] && break
  sleep 0.1
done
TOKEN="$(cat "$DATA_DIR/session.token")"
curl -fsS -H "Host: 127.0.0.1:47194" -H "Authorization: Bearer $TOKEN" \
  http://127.0.0.1:47194/v1/health
