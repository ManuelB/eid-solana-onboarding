#!/usr/bin/env bash
# Baut das Vertrags-PDF mit eingebettetem Smart-Contract-Quelltext.
#
#   vertrag/build.sh
#
# Ergebnis:  vertrag/Rahmenvertrag-eID-Onboarding.pdf
#            vertrag/terms_hash.txt   (Wert fuer initialize_agreement)
#
# Der terms_hash ist der SHA-256 des Pruefsummenverzeichnisses MANIFEST.sha256,
# das die Hashes aller eingebetteten Dateien enthaelt. Jede Aenderung am
# Vertragstext oder am Programm aendert damit den terms_hash.
set -euo pipefail
cd "$(dirname "$0")"
export LC_ALL=C

FASSUNG="${FASSUNG:-1.0}"
NETZWERK="${NETZWERK:-Solana Mainnet-Beta}"
EURC_MINT="${EURC_MINT:-HzwqbKZw8HxMN6bF2yFZNrht3c2iXXzpKcFu7uBEDKtr}"
OUT="Rahmenvertrag-eID-Onboarding.pdf"

rm -rf build
mkdir -p build/embed
cp ../programs/eid_onboarding/src/lib.rs    build/embed/lib.rs
cp ../programs/eid_onboarding/Cargo.toml    build/embed/programm-Cargo.toml
cp ../Cargo.toml                            build/embed/workspace-Cargo.toml
cp ../Cargo.lock ../Anchor.toml vertrag.tex build/embed/

( cd build/embed && sha256sum Anchor.toml Cargo.lock lib.rs programm-Cargo.toml \
    vertrag.tex workspace-Cargo.toml > MANIFEST.sha256 )

TERMS_HASH="$(sha256sum < build/embed/MANIFEST.sha256 | cut -d' ' -f1)"
SOURCE_HASH="$(sha256sum < build/embed/lib.rs | cut -d' ' -f1)"
PROGRAM_ID="$(sed -n 's/^declare_id!("\([1-9A-HJ-NP-Za-km-z]*\)");$/\1/p' build/embed/lib.rs)"
[ -n "$PROGRAM_ID" ] || { echo "Programm-Adresse (declare_id!) nicht gefunden" >&2; exit 1; }

cat > build/meta.tex <<META
\\newcommand{\\Fassung}{$FASSUNG}
\\newcommand{\\Netzwerk}{$NETZWERK}
\\newcommand{\\EurcMint}{$EURC_MINT}
\\newcommand{\\ProgramId}{$PROGRAM_ID}
\\newcommand{\\TermsHash}{$TERMS_HASH}
\\newcommand{\\SourceHash}{$SOURCE_HASH}
META

for pass in 1 2; do
  pdflatex -interaction=nonstopmode -halt-on-error -output-directory=build vertrag.tex \
    > build/latex-$pass.log 2>&1 || { tail -40 build/latex-$pass.log >&2; exit 1; }
done
cp build/vertrag.pdf "$OUT"

# Selbstpruefung: Anhaenge wieder herausloesen und gegen das Verzeichnis pruefen.
rm -rf build/check && mkdir build/check
pdfdetach -saveall -o build/check "$OUT" > /dev/null
( cd build/check && sha256sum --quiet -c MANIFEST.sha256 )
[ "$(sha256sum < build/check/MANIFEST.sha256 | cut -d' ' -f1)" = "$TERMS_HASH" ]

echo "$TERMS_HASH" > terms_hash.txt
echo "PDF:          vertrag/$OUT"
echo "Programm:     $PROGRAM_ID"
echo "lib.rs:       $SOURCE_HASH"
echo "terms_hash:   $TERMS_HASH"
