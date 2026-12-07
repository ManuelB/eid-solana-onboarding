#!/usr/bin/env bash
# Durchlauf aller CLI-Befehle gegen einen lokalen Test-Validator.
# Voraussetzung: 'anchor build' und 'npm install' sind gelaufen, die Solana-CLI
# (solana, solana-keygen, solana-test-validator) ist installiert.
#
# Hinweis: Im Docker-Image startet der Test-Validator mit Dockers
# Standard-Seccomp-Profil nicht (er benoetigt io_uring). Das Skript ist daher
# fuer einen Rechner mit lokal installierter Solana-CLI gedacht.
set -euo pipefail
cd "$(dirname "$0")/.."
W="$(mktemp -d)"
PROGRAM_ID="$(solana-keygen pubkey target/deploy/eid_onboarding-keypair.json)"
solana-test-validator --quiet --reset --ledger "$W/ledger" \
  --bpf-program "$PROGRAM_ID" target/deploy/eid_onboarding.so > "$W/validator.log" 2>&1 &
trap 'kill %1 2>/dev/null || true; rm -rf "$W"' EXIT

export ANCHOR_PROVIDER_URL=http://127.0.0.1:8899
for who in employer provider employee1 employee2; do
  solana-keygen new --no-bip39-passphrase --silent --outfile "$W/$who.json"
done
for i in $(seq 1 60); do solana -u "$ANCHOR_PROVIDER_URL" cluster-version >/dev/null 2>&1 && break; sleep 1; done
solana -u "$ANCHOR_PROVIDER_URL" cluster-version >/dev/null 2>&1 || {
  echo "Test-Validator startet nicht:" >&2; grep -m3 -iE "panicked|assertion" "$W/ledger/validator.log" >&2; exit 1; }
solana -u "$ANCHOR_PROVIDER_URL" airdrop 10 "$W/employer.json" >/dev/null
solana -u "$ANCHOR_PROVIDER_URL" airdrop 10 "$W/provider.json" >/dev/null

EURC_MINT="$(npx tsx app/e2e-setup.ts "$W/employer.json")"; export EURC_MINT
PROVIDER="$(solana-keygen pubkey "$W/provider.json")"
E1="$(solana-keygen pubkey "$W/employee1.json")"
E2="$(solana-keygen pubkey "$W/employee2.json")"
echo "erklaerung 1" > "$W/e1.asc"; echo "erklaerung 2" > "$W/e2.asc"; echo "falsch" > "$W/falsch.asc"

as()   { local who="$1"; shift; ANCHOR_WALLET="$W/$who.json" npx tsx app/cli.ts "$@"; }
fails() { if "$@" > "$W/out" 2>&1; then echo "FEHLER: haette scheitern muessen: $*"; cat "$W/out"; exit 1; fi; echo "  (erwartet abgelehnt: $(grep -m1 -oE 'Error Code: [A-Za-z]+|Nachweis-Hash stimmt nicht ueberein' "$W/out" || head -1 "$W/out"))"; }

echo "== init";      as employer init --provider "$PROVIDER" --id 1 --max 5 --deadline 2099-12-31 --review-days 0.0001 | tee "$W/init"
AGREEMENT="$(sed -n 's/^Vertragsinstanz: *//p' "$W/init")"
[ "$AGREEMENT" = "$(as employer address --employer "$(solana-keygen pubkey "$W/employer.json")" --provider "$PROVIDER" --id 1)" ]
echo "== submit ohne Deckung"; fails as provider submit --agreement "$AGREEMENT" --employee "$E1" --evidence "$W/e1.asc" --create-ata
echo "== fund";      as employer fund --agreement "$AGREEMENT" --amount 100
echo "== submit 1";  as provider submit --agreement "$AGREEMENT" --employee "$E1" --evidence "$W/e1.asc" --create-ata
echo "== approve mit falscher Datei"; fails as employer approve --agreement "$AGREEMENT" --employee "$E1" --evidence "$W/falsch.asc"
echo "== approve durch Dienstleister"; fails as provider approve --agreement "$AGREEMENT" --employee "$E1" --evidence "$W/e1.asc"
echo "== approve";   as employer approve --agreement "$AGREEMENT" --employee "$E1" --evidence "$W/e1.asc"
echo "== submit 2";  as provider submit --agreement "$AGREEMENT" --employee "$E2" --evidence "$W/e2.asc" --create-ata
echo "== withdraw zu viel"; fails as employer withdraw --agreement "$AGREEMENT" --amount 0,01
echo "== reject";    as employer reject --agreement "$AGREEMENT" --employee "$E2" --reason 4
echo "== resubmit";  as provider resubmit --agreement "$AGREEMENT" --employee "$E2" --evidence "$W/e2.asc"
echo "== claim nach Prueffrist"; sleep 12
as provider claim --agreement "$AGREEMENT" --employee "$E2"
echo "== close vor Fristende"; fails as employer close --agreement "$AGREEMENT"
echo "== show";      as employer show --agreement "$AGREEMENT" | tee "$W/show"
grep -q "Offen / bezahlt:   0 / 2" "$W/show"
grep -q "Treuhandkonto:     0 " "$W/show"
BAL="$(solana -u "$ANCHOR_PROVIDER_URL" account --output json "$(npx tsx -e '
const {getAssociatedTokenAddressSync}=require("@solana/spl-token");const {PublicKey}=require("@solana/web3.js");
console.log(getAssociatedTokenAddressSync(new PublicKey(process.argv[1]),new PublicKey(process.argv[2])).toBase58())' "$EURC_MINT" "$PROVIDER")" | node -e '
let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{const b=Buffer.from(JSON.parse(s).account.data[0],"base64");console.log(b.readBigUInt64LE(64).toString())})')"
echo "Guthaben Dienstleister (Basiseinheiten): $BAL"
[ "$BAL" = "100000000" ]
echo "E2E OK"
