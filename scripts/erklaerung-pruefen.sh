#!/usr/bin/env bash
# Fuer Auftraggeber und Dienstleister: prueft eine signierte Onboarding-Erklaerung.
#
#   scripts/erklaerung-pruefen.sh <Datei.asc> <Fingerabdruck des Beglaubigungsdienstes> [Vertragsinstanz]
#
# Geprueft wird:
#   1. gueltige Signatur der Erklaerung
#   2. der in der Erklaerung genannte Fingerabdruck gehoert zum signierenden Schluessel
#   3. der Schluessel traegt eine gueltige Beglaubigung des Beglaubigungsdienstes
#   4. (optional) die Erklaerung nennt die erwartete Vertragsinstanz
#
# Beide oeffentlichen Schluessel (Mitarbeiter, Beglaubigungsdienst) muessen im
# GnuPG-Schluesselbund liegen. Den Fingerabdruck des Beglaubigungsdienstes
# (z. B. pgp.governikus.de) bitte dessen offizieller Seite entnehmen.
set -euo pipefail
[ $# -ge 2 ] || { sed -n '2,14p' "$0" >&2; exit 2; }
FILE="$1"; CERTIFIER="$(tr -d ' ' <<<"$2" | tr a-f A-F)"; EXPECTED_AGREEMENT="${3:-}"
[[ "$CERTIFIER" =~ ^[0-9A-F]{40,64}$ ]] || { echo "Fingerabdruck des Beglaubigungsdienstes: 40 oder 64 Hexzeichen erwartet" >&2; exit 2; }
fail() { echo "NICHT BESTANDEN: $*" >&2; exit 1; }

TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
gpg --batch --status-fd 3 --output "$TMP/text" --verify "$FILE" 3> "$TMP/status" 2> "$TMP/err" \
  || fail "Signatur ungueltig oder Schluessel unbekannt: $(tail -1 "$TMP/err")"
VALID="$(awk '$2=="VALIDSIG"{print $NF}' "$TMP/status")"
[ -n "$VALID" ] || fail "keine gueltige Signatur gefunden"
grep -qE '^\[GNUPG:\] (EXPKEYSIG|REVKEYSIG|EXPSIG)' "$TMP/status" && fail "Schluessel oder Signatur abgelaufen bzw. widerrufen"
PRIMARY="$VALID"

field() { sed -n "s/^$1:[[:space:]]*//p" "$TMP/text" | tr -d '\r' | head -1; }
[ "$(head -1 "$TMP/text" | tr -d '\r')" = "ONBOARDING-ERKLAERUNG v1" ] || fail "kein Erklaerungstext nach Anlage 2"
STATED="$(field 'OpenPGP-Fingerabdruck' | tr -d ' ' | tr a-f A-F)"
WALLET="$(field 'Wallet-Adresse')"
AGREEMENT="$(field 'Vertragsinstanz')"
[ "$STATED" = "$PRIMARY" ] || fail "Fingerabdruck in der Erklaerung ($STATED) passt nicht zum Signaturschluessel ($PRIMARY)"
[[ "$WALLET" =~ ^[1-9A-HJ-NP-Za-km-z]{32,44}$ ]] || fail "Wallet-Adresse fehlt oder ist ungueltig"
[ -z "$EXPECTED_AGREEMENT" ] || [ "$AGREEMENT" = "$EXPECTED_AGREEMENT" ] || fail "Erklaerung nennt eine andere Vertragsinstanz ($AGREEMENT)"

[ "$CERTIFIER" != "$PRIMARY" ] || fail "Beglaubigungsdienst und Signaturschluessel sind identisch (Eigenbeglaubigung)"
# Beglaubigung: gute ("!") Zertifizierungssignatur des Dienstes auf einer Namens-Kennung
gpg --batch --with-colons --list-keys "$CERTIFIER" > /dev/null 2>&1 || fail "Schluessel des Beglaubigungsdienstes nicht im Schluesselbund"
CERTIFIED="$(gpg --batch --with-colons --check-sigs "$PRIMARY" 2>/dev/null | awk -F: -v c="$CERTIFIER" '
  $1=="uid" { uid=$10; valid=($2!="r" && $2!="e") }
  $1=="sig" && $2=="!" && valid && (toupper($13)==c || (length($13)==0 && $5==substr(c,length(c)-15))) { print uid; exit }')"
[ -n "$CERTIFIED" ] || fail "keine gueltige Beglaubigung durch $CERTIFIER auf dem Schluessel $PRIMARY"

echo "BESTANDEN"
echo "Beglaubigte Kennung: $CERTIFIED"
echo "OpenPGP-Schluessel:  $PRIMARY"
echo "Vertragsinstanz:     $AGREEMENT"
echo "Wallet-Adresse:      $WALLET"
echo "Nachweis-Hash:       $(sha256sum < "$FILE" | cut -d' ' -f1)"
