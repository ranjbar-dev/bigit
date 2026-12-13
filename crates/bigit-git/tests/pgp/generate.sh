#!/usr/bin/env bash
# Regenerates the OpenPGP fixtures used by tests/openpgp.rs.
#
# Throwaway keys are created in a temporary GNUPGHOME that is deleted on exit.
# Only public certificates, raw signed commit objects and the generation time
# are written to the repository. Private key material never leaves the temp dir.
#
# Usage: crates/bigit-git/tests/pgp/generate.sh   (needs gpg >= 2.2 and git)
set -euo pipefail
OUT="$(cd "$(dirname "$0")" && pwd)"
WORK="$(mktemp -d)"
trap 'gpgconf --homedir "$WORK/gnupg" --kill all >/dev/null 2>&1 || true; rm -rf "$WORK"' EXIT
export GNUPGHOME="$WORK/gnupg"
mkdir "$GNUPGHOME" && chmod 700 "$GNUPGHOME" 2>/dev/null || true
rm -rf "$OUT/keys" "$OUT/commits"
mkdir -p "$OUT/keys" "$OUT/commits"
NOW=$(date +%s)
DAY=86400
G=(gpg --batch --no-tty --pinentry-mode loopback --passphrase "")
at() { echo "--faked-system-time=$1!"; }
fpr() { gpg --with-colons --list-keys "<$1>" | awk -F: '/^fpr/{print $10; exit}'; }
gen() { # name algo usage expire [created]
  local ft=(); [ -n "${5:-}" ] && ft=("$(at "$5")")
  "${G[@]}" "${ft[@]}" --quick-gen-key "Fixture $1 <$1@example.test>" "$2" "$3" "$4" 2>/dev/null
}

gen ed ed25519 sign,cert never
gen rsa rsa4096 sign,cert never
gen rsa2k rsa2048 sign,cert never
gen p256 nistp256 sign,cert never
gen other ed25519 sign,cert never
gen sub ed25519 cert never
"${G[@]}" --quick-add-key "$(fpr sub@example.test)" ed25519 sign never 2>/dev/null
gen subrev ed25519 cert never
"${G[@]}" --quick-add-key "$(fpr subrev@example.test)" ed25519 sign never 2>/dev/null
gen exp ed25519 sign,cert never $((NOW - 10 * DAY))
gen old ed25519 sign,cert 2d $((NOW - 10 * DAY))
gen rev ed25519 sign,cert never
gen soft ed25519 sign,cert never $((NOW - 10 * DAY))

# git calls this wrapper; FAKE pins the signing clock and EXTRA adds options.
cat > "$WORK/gpgw" <<EOF
#!/usr/bin/env bash
exec gpg --homedir "$GNUPGHOME" \${FAKE:+--faked-system-time=\$FAKE!} \${EXTRA:-} "\$@"
EOF
chmod +x "$WORK/gpgw"
git init -q "$WORK/repo"
cd "$WORK/repo"
commit() { # file key [fake-time] [extra gpg options]
  FAKE="${3:-}" EXTRA="${4:-}" GIT_COMMITTER_DATE="${3:-$NOW} +0000" GIT_AUTHOR_DATE="${3:-$NOW} +0000" \
    git -c user.name="Fixture $2" -c user.email="$2@example.test" -c user.signingkey="$(fpr "$2@example.test")" \
      -c gpg.program="$WORK/gpgw" -c gpg.format=openpgp commit -q -S --allow-empty -m "fixture $1"
  git cat-file commit HEAD > "$OUT/commits/$1.raw"
}
commit ed ed
commit rsa rsa
commit rsa2k rsa2k
commit p256 p256
commit sub sub
commit subrev subrev
commit other other
commit exp exp
commit old old $((NOW - 9 * DAY))
commit rev rev
commit soft-before soft $((NOW - 9 * DAY))
commit soft-after soft $((NOW - 2 * DAY))
commit future ed $((NOW + 3600))
commit sigexp ed "" "--default-sig-expire 1d"
commit sha1 rsa "" "--digest-algo SHA1"
sed 's/^fixture ed$/fixture eve/' "$OUT/commits/ed.raw" > "$OUT/commits/ed-tampered.raw"

# Expire "exp" retroactively: a self-signature dated nine days ago sets the expiry
# to one day after that, so the commit made now postdates the expiry.
"${G[@]}" "$(at $((NOW - 9 * DAY)))" --quick-set-expire "$(fpr exp@example.test)" 1d 2>/dev/null
# Hard revocation (reason 0, "no reason specified") from GnuPG's revocation certificate.
sed 's/^:-----BEGIN/-----BEGIN/' "$GNUPGHOME/openpgp-revocs.d/$(fpr rev@example.test).rev" |
  "${G[@]}" --import 2>/dev/null
# Soft revocation (reason 2, "key is superseded") dated five days ago.
printf 'y\n2\n\ny\n' | gpg --no-tty --pinentry-mode loopback --passphrase "" --command-fd 0 \
  "$(at $((NOW - 5 * DAY)))" --armor --output "$WORK/soft.rev" --gen-revoke "$(fpr soft@example.test)" 2>/dev/null
"${G[@]}" --import "$WORK/soft.rev" 2>/dev/null
# Hard revocation of the signing subkey of "subrev".
printf 'key 1\nrevkey\ny\n0\n\ny\nsave\n' | gpg --no-tty --pinentry-mode loopback --passphrase "" \
  --command-fd 0 --edit-key "$(fpr subrev@example.test)" 2>/dev/null

for n in ed rsa rsa2k p256 other sub subrev exp old rev soft; do
  gpg --armor --export "<$n@example.test>" > "$OUT/keys/$n.asc"
  gpg --armor --export-options export-minimal --export "<$n@example.test>" > "$OUT/keys/$n.min.asc"
done
echo "$NOW" > "$OUT/now.txt"
gpg --with-colons --list-keys | grep -E '^(pub|sub|uid)' | cut -d: -f1,2,3,4,5,6,7,12
