#!/usr/bin/env bash
# Fuer Mitarbeiter: erzeugt die Onboarding-Erklaerung (Anlage 2 des Vertrags)
# und signiert sie mit dem eID-beglaubigten OpenPGP-Schluessel.
#
#   scripts/erklaerung-erstellen.sh <Vertragsinstanz> <Wallet-Adresse> <Schluessel-ID oder Fingerabdruck>
#
# Ergebnis: onboarding-erklaerung-<Wallet>.txt.asc  (unveraendert als Anhang versenden)
set -euo pipefail
[ $# -eq 3 ] || { sed -n '2,7p' "$0" >&2; exit 2; }
AGREEMENT="$1"; WALLET="$2"; KEY="$3"
B58='^[1-9A-HJ-NP-Za-km-z]{32,44}$'
[[ "$AGREEMENT" =~ $B58 ]] || { echo "Vertragsinstanz: keine Solana-Adresse" >&2; exit 2; }
[[ "$WALLET" =~ $B58 ]]    || { echo "Wallet-Adresse: keine Solana-Adresse" >&2; exit 2; }

FPR="$(gpg --batch --with-colons --list-secret-keys "$KEY" | awk -F: '$1=="fpr"{print $10; exit}')"
[ -n "$FPR" ] || { echo "Kein geheimer Schluessel fuer '$KEY' gefunden" >&2; exit 1; }

OUT="onboarding-erklaerung-$WALLET.txt"
cat > "$OUT" <<TXT
ONBOARDING-ERKLAERUNG v1
Vertragsinstanz: $AGREEMENT
Wallet-Adresse:  $WALLET
OpenPGP-Fingerabdruck: $FPR
Datum (UTC): $(date -u +%F)
Zufallswert: $(head -c 16 /dev/urandom | od -An -tx1 | tr -d ' \n')

Ich habe die genannte Wallet selbst erzeugt und kontrolliere ihren
privaten Schluessel allein. Ich nehme freiwillig am Onboarding teil und
teile meinem Arbeitgeber hiermit meine Wallet-Adresse mit. Mir ist
bekannt, dass die Wallet-Adresse und der Hashwert dieser Erklaerung
dauerhaft oeffentlich in der Solana-Blockchain gespeichert werden.
TXT
gpg --local-user "$FPR" --digest-algo SHA256 --clearsign --output "$OUT.asc" "$OUT"
rm -f "$OUT"
echo "Signierte Erklaerung: $OUT.asc"
echo "Nachweis-Hash:        $(sha256sum < "$OUT.asc" | cut -d' ' -f1)"
