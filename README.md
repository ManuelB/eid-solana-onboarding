# eID-Onboarding mit EURC-Vergütung auf Solana

Ein Auftraggeber vergütet einen Dienstleister mit 50 EURC je Mitarbeiter, der

1. einen OpenPGP-Schlüssel per Online-Ausweis beglaubigen lässt,
2. sich eine Solana-Wallet mit EURC-Konto erstellt und
3. die Wallet-Adresse dem Auftraggeber mit einer signierten Erklärung mitteilt.

Die Vergütung liegt treuhänderisch in einem Solana-Programm und wird nach
Bestätigung durch den Auftraggeber oder nach Ablauf der Prüffrist ausgezahlt.

| Pfad | Inhalt |
|---|---|
| `programs/eid_onboarding/src/lib.rs` | Smart Contract (Anchor 1.0) |
| `programs/eid_onboarding/tests/escrow.rs` | 16 Tests gegen das kompilierte Programm (LiteSVM) |
| `vertrag/vertrag.tex`, `vertrag/build.sh` | Vertragstext und PDF-Build mit eingebettetem Quelltext |
| `vertrag/Rahmenvertrag-eID-Onboarding.pdf` | Vertrag zum Signieren (QES) |
| `app/cli.ts` | Kommandozeilenwerkzeug für beide Parteien |
| `scripts/erklaerung-*.sh` | Onboarding-Erklärung erzeugen und prüfen (GnuPG) |

## Ablauf

```
Auftraggeber            Dienstleister            Mitarbeiter
init, fund  ───────────────────────────────────────────────────
                        begleitet  ───────────►  Schlüssel + eID-Beglaubigung,
                                                 Wallet, signierte Erklärung
                        submit (Wallet, Hash)  ◄─ Erklärung an beide
approve  → 50 EURC an Dienstleister
reject   → Reservierung frei, Nachbesserung (max. 3 Einreichungen)
(schweigt 14 Tage)      claim  → 50 EURC
withdraw (freies Guthaben), close (nach Fristende)
```

In der Blockchain stehen nur Adressen, Beträge, Zeitstempel, Status und der
SHA-256 der Erklärung, keine Namen und keine OpenPGP-Fingerabdrücke.

## Bauen und testen

Lokal ist nur Docker nötig; gebaut wird im offiziellen Anchor-Image.

```bash
scripts/in-docker.sh anchor build
scripts/in-docker.sh cargo test --test escrow
npm install && npx tsx app/offline-check.ts   # CLI gegen die IDL prüfen
```

`scripts/e2e-local.sh` spielt alle CLI-Befehle gegen einen lokalen
Test-Validator durch. Es braucht eine lokal installierte Solana-CLI; im
Docker-Image startet der Validator mit Dockers Standardprofil nicht.

## Vertrags-PDF

```bash
vertrag/build.sh
```

Das Skript bettet `lib.rs`, die Build-Dateien, die LaTeX-Quelle und ein
Prüfsummenverzeichnis als PDF-Anhänge ein, druckt Quelltext und Prüfsummen
zusätzlich als Anlagen und prüft die Anhänge anschließend selbst. Der
`terms_hash` (SHA-256 des Prüfsummenverzeichnisses) steht in § 5 Abs. 9 und in
`vertrag/terms_hash.txt`; `init` schreibt ihn in die Vertragsinstanz.

Nachprüfen aus einem signierten PDF:

```bash
mkdir pruefung && pdfdetach -saveall -o pruefung Rahmenvertrag-eID-Onboarding.pdf
(cd pruefung && sha256sum -c MANIFEST.sha256 && sha256sum MANIFEST.sha256)
```

Reihenfolge: erst Programm deployen (die Programm-Adresse steht im Quelltext
und damit im PDF), dann PDF bauen, Parameterblatt ausfüllen, signieren, danach
`init`. Jede Änderung an Vertragstext oder Programm ändert den `terms_hash`.

## Deployment

```bash
solana program deploy target/deploy/eid_onboarding.so \
  --program-id target/deploy/eid_onboarding-keypair.json -u mainnet-beta
```

`target/deploy/eid_onboarding-keypair.json` ist der geheime Schlüssel der
Programm-Adresse und liegt nicht im Repository (`target/` ist ignoriert):
sichern. Der Vertrag (§ 5 Abs. 8) verlangt, dass das Programm während der
Laufzeit nicht geändert wird, am einfachsten durch
`solana program set-upgrade-authority <Programm-Adresse> --final`.

## Benutzung

```bash
export ANCHOR_PROVIDER_URL=https://api.mainnet-beta.solana.com
export ANCHOR_WALLET=~/.config/solana/id.json

# Auftraggeber
npm run cli -- init --provider <Dienstleister> --id 1 --max 20 --deadline 2027-06-30
npm run cli -- fund --agreement <Instanz> --amount 1000

# Mitarbeiter
scripts/erklaerung-erstellen.sh <Instanz> <Wallet> <Schlüssel-ID>

# Dienstleister
npm run cli -- submit --agreement <Instanz> --employee <Wallet> --evidence <Datei.asc> --create-ata

# Auftraggeber
scripts/erklaerung-pruefen.sh <Datei.asc> <Fingerabdruck Beglaubigungsdienst> <Instanz>
npm run cli -- approve --agreement <Instanz> --employee <Wallet> --evidence <Datei.asc>
npm run cli -- show --agreement <Instanz>
```

`npm run cli -- help` zeigt alle Befehle. `approve` vergleicht den Hash der
vorliegenden Datei mit dem eingereichten Hash und bricht bei Abweichung ab.
Den Fingerabdruck des Beglaubigungsdienstes bitte der offiziellen Seite des
Dienstes entnehmen (pgp.governikus.de); er ist hier bewusst nicht hinterlegt.
