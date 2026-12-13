#!/bin/sh
# Idempotent mail relay setup. Runs offline in the mail image (compose profile "setup").
# Generates, only when missing: the DKIM key, an internal CA and the relay TLS certificate.
# Derives the relay's password hash from secrets/smtp_password and prints the DNS records.
# Never prints private key material.
set -eu
umask 077

dir=${MAIL_SECRETS_DIR:-/secrets}
domain=bigit.nshub.net
selector=bigit1
relay_name=mail
mail_uid=10025
app_uid=10001

cd "$dir"
[ -f smtp_password ] || { echo "secrets/smtp_password is missing; run the init profile first" >&2; exit 1; }

own() { # owner mode file...
  o=$1 m=$2; shift 2
  chown "$o:$o" "$@"
  chmod "$m" "$@"
}

if [ ! -s dkim_private_key ]; then
  openssl genpkey -quiet -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out dkim_private_key.tmp
  mv dkim_private_key.tmp dkim_private_key
  echo "generated DKIM key (RSA 2048, selector $selector)"
fi
own "$mail_uid" 0600 dkim_private_key

if [ ! -s mail_ca_key ] || [ ! -s mail_ca.pem ]; then
  rm -f mail_ca_key mail_ca.pem mail_tls_cert mail_tls_key
  openssl req -x509 -new -quiet -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
    -keyout mail_ca_key.tmp -out mail_ca.pem.tmp -days 3650 -subj "/CN=BiGit internal mail CA" \
    -addext basicConstraints=critical,CA:TRUE,pathlen:0 -addext keyUsage=critical,keyCertSign,cRLSign 2>/dev/null
  mv mail_ca_key.tmp mail_ca_key
  mv mail_ca.pem.tmp mail_ca.pem
  echo "generated internal mail CA"
fi
own 0 0600 mail_ca_key
own "$app_uid" 0600 mail_ca.pem

renew=0
if [ ! -s mail_tls_cert ] || [ ! -s mail_tls_key ]; then
  renew=1
elif ! openssl x509 -in mail_tls_cert -noout -checkend 2592000 >/dev/null; then
  renew=1
elif ! openssl verify -CAfile mail_ca.pem mail_tls_cert >/dev/null 2>&1; then
  renew=1
fi
if [ "$renew" = 1 ]; then
  ext=$(mktemp)
  printf '%s\n' "basicConstraints=critical,CA:FALSE" "keyUsage=critical,digitalSignature" \
    "extendedKeyUsage=serverAuth" "subjectAltName=DNS:$relay_name" > "$ext"
  openssl req -new -quiet -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
    -keyout mail_tls_key.tmp -out "$ext.csr" -subj "/CN=$relay_name" 2>/dev/null
  openssl x509 -req -in "$ext.csr" -CA mail_ca.pem -CAkey mail_ca_key -CAcreateserial \
    -CAserial "$ext.srl" -days 825 -sha256 -extfile "$ext" -out mail_tls_cert.tmp 2>/dev/null
  rm -f "$ext" "$ext.csr" "$ext.srl"
  mv mail_tls_key.tmp mail_tls_key
  mv mail_tls_cert.tmp mail_tls_cert
  echo "issued relay certificate for DNS:$relay_name (valid 825 days)"
fi
own "$mail_uid" 0600 mail_tls_key mail_tls_cert

# The relay stores only a SHA-256 hash of the worker's 256-bit random submission password.
hash="$(tr -d '\r\n' < smtp_password | openssl dgst -sha256 -hex | sed 's/^.*= *//')"
if [ ! -f smtp_auth ] || [ "$(cat smtp_auth)" != "$hash" ]; then
  printf '%s' "$hash" > smtp_auth.tmp
  mv smtp_auth.tmp smtp_auth
  echo "updated relay submission hash"
fi
own "$mail_uid" 0600 smtp_auth

pub=$(openssl pkey -in dkim_private_key -pubout -outform DER | openssl base64 -A)
# TXT strings are limited to 255 characters; split the record value.
chunks=$(printf '%s' "v=DKIM1; k=rsa; p=$pub" | fold -w 250 | sed 's/.*/"&"/' | tr '\n' ' ')

cat <<EOF

Create these DNS records (DNS only), then set the server's reverse DNS (PTR) to $domain:

  $domain.  TXT  "v=spf1 a -all"
  $selector._domainkey.$domain.  TXT  $chunks
  _dmarc.$domain.  TXT  "v=DMARC1; p=quarantine; adkim=s; aspf=s"

EOF
