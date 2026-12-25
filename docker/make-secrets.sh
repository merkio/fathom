#!/bin/sh
# An access token and a self-signed certificate for localhost, in docker/secrets/. For a real
# host, use a certificate of its name. Existing files are kept.
set -eu
dir=$(cd "$(dirname "$0")" && pwd)/secrets
umask 077
mkdir -p "$dir"
[ -s "$dir/fathom_token" ] || openssl rand -hex 32 >"$dir/fathom_token"
[ -s "$dir/tls.key" ] || openssl req -x509 -newkey rsa:2048 -nodes -days 365 -subj /CN=localhost \
    -addext "subjectAltName=DNS:localhost,IP:127.0.0.1" -keyout "$dir/tls.key" -out "$dir/tls.crt" 2>/dev/null
# The folder is private; the files in it must be readable by the users inside the containers.
chmod 0444 "$dir/fathom_token" "$dir/tls.crt" "$dir/tls.key"
