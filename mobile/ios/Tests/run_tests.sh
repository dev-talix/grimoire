#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
IOS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

# Generate two ephemeral self-signed certs for real TLS pinning tests (never trusted by System CA).
for name in certA certB; do
  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
    -keyout "$TMP_DIR/$name.key" -out "$TMP_DIR/$name.pem" \
    -days 1 -subj "/CN=Grimoire-$name" >/dev/null 2>&1
  openssl x509 -in "$TMP_DIR/$name.pem" -outform der -out "$TMP_DIR/$name.der"
  openssl pkcs12 -export -out "$TMP_DIR/$name.p12" \
    -inkey "$TMP_DIR/$name.key" -in "$TMP_DIR/$name.pem" \
    -passout pass:test >/dev/null 2>&1
done

swiftc -parse-as-library -Onone \
  "$IOS_DIR/Grimoire/MacAddress.swift" \
  "$IOS_DIR/Grimoire/PairingStore.swift" \
  "$IOS_DIR/Grimoire/LanDiscovery.swift" \
  "$IOS_DIR/Grimoire/Transport.swift" \
  "$IOS_DIR/Grimoire/ConnectionRouter.swift" \
  "$IOS_DIR/Grimoire/PairedMacs.swift" \
  "$SCRIPT_DIR/ConnectivityTests.swift" \
  -o "$TMP_DIR/connectivity-tests"

GRIMOIRE_TEST_CERT_DIR="$TMP_DIR" "$TMP_DIR/connectivity-tests"
