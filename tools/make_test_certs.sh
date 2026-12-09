#!/bin/sh
# Makes the test signing identities in crates/core/tests/fixtures:
# self-signed certificates with their keys, as PKCS #12 files whose
# password is "test". Run from the repository root. These keys are for
# tests only: they are public, so nothing signed with them proves anything.
set -e
out=crates/core/tests/fixtures
work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
openssl req -x509 -newkey rsa:2048 -nodes -days 7300 -sha256 \
  -subj "/CN=Test Signer/O=pdf2word tests/C=GB" \
  -keyout "$work/rsa.key" -out "$work/rsa.crt"
openssl pkcs12 -export -inkey "$work/rsa.key" -in "$work/rsa.crt" \
  -name "Test Signer" -passout pass:test -out "$out/signer-rsa.p12"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 7300 -sha256 \
  -subj "/CN=Test EC Signer/O=pdf2word tests/C=GB" \
  -keyout "$work/ec.key" -out "$work/ec.crt"
openssl pkcs12 -export -inkey "$work/ec.key" -in "$work/ec.crt" \
  -name "Test EC Signer" -passout pass:test -out "$out/signer-ec.p12"
