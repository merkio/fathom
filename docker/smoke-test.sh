#!/bin/sh
# Builds the image, starts the compose example and checks it from outside and inside. Leaves
# nothing running. COMPOSE and CONTAINER_CLI choose the tools (default: Docker's).
set -eu
cd "$(dirname "$0")/.."
compose=${COMPOSE:-docker compose}
cli=${CONTAINER_CLI:-docker}

[ -f docker/.env ] && kept=yes || kept=no
[ "$kept" = yes ] || cp docker/example.env docker/.env
docker/make-secrets.sh

finish() {
    status=$?
    [ "$status" = 0 ] || $compose -f docker/compose.yaml logs --tail 50 fathom proxy || true
    $compose -f docker/compose.yaml down --volumes >/dev/null 2>&1 || true
    [ "$kept" = yes ] || rm -f docker/.env
    exit "$status"
}
trap finish EXIT

$compose -f docker/compose.yaml up -d

NODE_EXTRA_CA_CERTS=docker/secrets/tls.crt node docker/smoke.mjs

fathom=$($cli ps -q --filter label=com.docker.compose.project=fathom --filter label=com.docker.compose.service=fathom)
inside() { $cli exec "$fathom" "$@"; }
[ "$(inside id -u)" = 10001 ] || { echo "not running as the fathom user" >&2; exit 1; }
if inside touch /usr/share/fathom/x 2>/dev/null; then
    echo "the root file system is writable" >&2
    exit 1
fi
inside fathom-server healthcheck
for tool in pg_dump pg_restore psql mysqldump mysql mariadb-dump mariadb; do
    inside "$tool" --version
done
# A token that was given is not in the log.
if $cli logs "$fathom" 2>&1 | grep -q "$(cat docker/secrets/fathom_token)"; then
    echo "the token was logged" >&2
    exit 1
fi
for attempt in $(seq 1 60); do
    health=$($cli inspect --format '{{.State.Health.Status}}' "$fathom")
    [ "$health" = healthy ] && break
    [ "$attempt" = 60 ] && { echo "health: $health" >&2; exit 1; }
    sleep 1
done
echo "container checks passed"
