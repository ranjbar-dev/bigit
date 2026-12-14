#!/bin/sh
# Development only (deploy/docker-compose.dev.yml, profile `ci`). Runs once before the
# runner services start:
# 1. Hands the registration-token volume to UID 10001, so `runner-token` (bigit-admin)
#    writes the token without root and the runner reads it.
# 2. Issues the TLS certificate of the runner gateway (`bigit.ci.internal`), so the runner
#    and its job containers reach BiGit over verified HTTPS. A throw-away CA signs it and
#    its key is deleted at once. /tls (certificate and key) is mounted only into the
#    gateway, /trust (the public CA certificate) only into the runner. A certificate that
#    is valid for 30 more days is kept.
set -eu
umask 077
chmod 0700 /registration
chown 10001:10001 /registration

host=bigit.ci.internal
if [ -s /tls/server.crt ] && [ -s /tls/server.key ] && [ -s /trust/ca.pem ] &&
	openssl x509 -in /tls/server.crt -noout -checkend 2592000 >/dev/null &&
	openssl verify -CAfile /trust/ca.pem /tls/server.crt >/dev/null 2>&1; then
	echo "the runner gateway certificate is current"
	exit 0
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
openssl ecparam -name prime256v1 -genkey -noout -out "$work/ca.key"
openssl req -x509 -new -key "$work/ca.key" -sha256 -days 400 \
	-subj "/CN=BiGit development runner CA" \
	-addext "basicConstraints=critical,CA:TRUE,pathlen:0" \
	-addext "keyUsage=critical,keyCertSign,cRLSign" \
	-out "$work/ca.pem"
openssl ecparam -name prime256v1 -genkey -noout -out "$work/server.key"
openssl req -new -key "$work/server.key" -subj "/CN=$host" -out "$work/server.csr"
printf '%s\n' \
	"basicConstraints=critical,CA:FALSE" \
	"keyUsage=critical,digitalSignature" \
	"extendedKeyUsage=serverAuth" \
	"subjectAltName=DNS:$host" >"$work/ext"
openssl x509 -req -in "$work/server.csr" -CA "$work/ca.pem" -CAkey "$work/ca.key" \
	-CAcreateserial -sha256 -days 397 -extfile "$work/ext" -out "$work/server.crt"
install -m 0600 "$work/server.key" /tls/server.key
install -m 0644 "$work/server.crt" /tls/server.crt
install -m 0644 "$work/ca.pem" /trust/ca.pem
echo "issued the runner gateway certificate for $host"
