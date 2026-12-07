// Kommandozeilenwerkzeug fuer das Programm eid_onboarding.
//
//   npm run cli -- <befehl> [--option wert ...]
//
// Verbindung und Schluessel wie bei Anchor ueblich:
//   ANCHOR_PROVIDER_URL  RPC-Adresse (z. B. https://api.mainnet-beta.solana.com)
//   ANCHOR_WALLET        Pfad zur Keypair-Datei des Handelnden
//   EURC_MINT            optional, abweichende Mint-Adresse (Tests)

import * as anchor from "@anchor-lang/core";
import { BN, Program } from "@anchor-lang/core";
import {
  ASSOCIATED_TOKEN_PROGRAM_ID,
  createAssociatedTokenAccountIdempotentInstruction,
  getAssociatedTokenAddressSync,
} from "@solana/spl-token";
import { PublicKey, SystemProgram } from "@solana/web3.js";
import { createHash } from "crypto";
import { existsSync, readFileSync } from "fs";
import { join } from "path";

const EURC_MINT = "HzwqbKZw8HxMN6bF2yFZNrht3c2iXXzpKcFu7uBEDKtr";
const ROOT = join(__dirname, "..");
const STATUS = ["eingereicht", "bezahlt", "abgelehnt"];

const HELP = `Befehle (A = Auftraggeber, D = Dienstleister):

  init      A  --provider <Adresse> --id <Nr> --max <Anzahl> --deadline <JJJJ-MM-TT>
               [--reward 50] [--review-days 14] [--terms-hash <hex>]
  fund      A  --agreement <Adresse> --amount <EURC>
  submit    D  --agreement <Adresse> --employee <Wallet> --evidence <Datei>
               [--create-ata]   legt das EURC-Konto des Mitarbeiters an, falls es fehlt
  resubmit  D  --agreement <Adresse> --employee <Wallet> --evidence <Datei>
  approve   A  --agreement <Adresse> --employee <Wallet> --evidence <Datei>
  reject    A  --agreement <Adresse> --employee <Wallet> --reason <1-255>
  claim     D  --agreement <Adresse> --employee <Wallet>
  withdraw  A  --agreement <Adresse> --amount <EURC>
  close     A  --agreement <Adresse>
  show         --agreement <Adresse> [--employee <Wallet>]
  address      --employer <Adresse> --provider <Adresse> --id <Nr>

Ablehnungsgruende (Vorschlag): 1 Voraussetzung nach § 3 fehlt, 2 kein Mitarbeiter,
3 bereits verguetet, 4 Nachweis-Hash stimmt nicht.`;

function parseArgs(argv: string[]): { cmd: string; opt: Record<string, string> } {
  const [cmd = "help", ...rest] = argv;
  const opt: Record<string, string> = {};
  for (let i = 0; i < rest.length; i++) {
    const a = rest[i];
    if (!a.startsWith("--")) throw new Error(`Unerwartetes Argument: ${a}`);
    const next = rest[i + 1];
    if (next === undefined || next.startsWith("--")) opt[a.slice(2)] = "true";
    else opt[a.slice(2)] = rest[++i];
  }
  return { cmd, opt };
}

function need(opt: Record<string, string>, name: string): string {
  const v = opt[name];
  if (v === undefined || v === "true") throw new Error(`Option --${name} fehlt`);
  return v;
}

function pk(value: string, what: string): PublicKey {
  try {
    return new PublicKey(value);
  } catch {
    throw new Error(`${what}: keine gueltige Solana-Adresse (${value})`);
  }
}

/** Dezimalbetrag ("50", "12,5") exakt in Basiseinheiten umrechnen. */
function toBaseUnits(text: string, decimals: number): BN {
  const m = /^(\d+)(?:[.,](\d+))?$/.exec(text.trim());
  if (!m) throw new Error(`Ungueltiger Betrag: ${text}`);
  const frac = m[2] ?? "";
  if (frac.length > decimals) throw new Error(`Betrag hat mehr als ${decimals} Nachkommastellen`);
  return new BN(m[1] + frac.padEnd(decimals, "0"));
}

function fromBaseUnits(value: BN | bigint, decimals: number): string {
  const s = value.toString().padStart(decimals + 1, "0");
  const frac = s.slice(s.length - decimals).replace(/0+$/, "");
  return s.slice(0, s.length - decimals) + (frac ? "," + frac : "");
}

function hex32(text: string, what: string): number[] {
  if (!/^[0-9a-fA-F]{64}$/.test(text)) throw new Error(`${what}: 64 Hexadezimalzeichen erwartet`);
  return Array.from(Buffer.from(text, "hex"));
}

function fileHash(path: string): number[] {
  return Array.from(createHash("sha256").update(readFileSync(path)).digest());
}

const hex = (bytes: number[]) => Buffer.from(bytes).toString("hex");

/** Letzte Sekunde des angegebenen Tages (UTC). */
function endOfDayUtc(date: string): BN {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(date);
  if (!m) throw new Error("Datum im Format JJJJ-MM-TT erwartet");
  const ms = Date.UTC(+m[1], +m[2] - 1, +m[3]);
  if (new Date(ms).toISOString().slice(0, 10) !== date) throw new Error(`Ungueltiges Datum: ${date}`);
  return new BN(ms / 1000 + 86400 - 1);
}

const utc = (ts: BN) => (ts.isZero() ? "-" : new Date(ts.toNumber() * 1000).toISOString().replace(".000Z", "Z"));

async function main() {
  const { cmd, opt } = parseArgs(process.argv.slice(2));
  if (cmd === "help" || opt.help) {
    console.log(HELP);
    return;
  }

  const idlPath = join(ROOT, "target", "idl", "eid_onboarding.json");
  if (!existsSync(idlPath)) throw new Error("target/idl/eid_onboarding.json fehlt: zuerst 'anchor build' ausfuehren");
  const idl = JSON.parse(readFileSync(idlPath, "utf8"));
  const provider = anchor.AnchorProvider.env();
  anchor.setProvider(provider);
  const program = new Program(idl, provider) as Program<any>;
  const accounts = program.account as any;
  const me = provider.wallet.publicKey;
  const conn = provider.connection;

  const agreementAddress = (employer: PublicKey, prov: PublicKey, id: BN) =>
    PublicKey.findProgramAddressSync(
      [Buffer.from("agreement"), employer.toBuffer(), prov.toBuffer(), id.toArrayLike(Buffer, "le", 8)],
      program.programId
    )[0];
  const onboardingAddress = (agreement: PublicKey, employee: PublicKey) =>
    PublicKey.findProgramAddressSync(
      [Buffer.from("onboarding"), agreement.toBuffer(), employee.toBuffer()],
      program.programId
    )[0];

  /** Mint samt zustaendigem Token-Programm und Dezimalstellen. */
  async function mintInfo(mint: PublicKey) {
    const info = await conn.getParsedAccountInfo(mint);
    const data = info.value?.data as any;
    if (!info.value || !data?.parsed || data.parsed.type !== "mint") throw new Error(`Kein Token-Mint: ${mint}`);
    return { mint, tokenProgram: info.value.owner, decimals: data.parsed.info.decimals as number };
  }

  async function loadAgreement() {
    const address = pk(need(opt, "agreement"), "--agreement");
    const state = await accounts.agreement.fetch(address);
    const mint = await mintInfo(state.mint);
    const ata = (owner: PublicKey) =>
      getAssociatedTokenAddressSync(mint.mint, owner, true, mint.tokenProgram, ASSOCIATED_TOKEN_PROGRAM_ID);
    return { address, state, ...mint, ata };
  }

  const done = (sig: string) => console.log(`Transaktion: ${sig}`);

  switch (cmd) {
    case "address": {
      const a = agreementAddress(
        pk(need(opt, "employer"), "--employer"),
        pk(need(opt, "provider"), "--provider"),
        new BN(need(opt, "id"))
      );
      console.log(a.toBase58());
      break;
    }

    case "init": {
      const prov = pk(need(opt, "provider"), "--provider");
      const id = new BN(need(opt, "id"));
      const m = await mintInfo(pk(process.env.EURC_MINT ?? EURC_MINT, "EURC_MINT"));
      const termsFile = join(ROOT, "vertrag", "terms_hash.txt");
      const termsHex = opt["terms-hash"] ?? (existsSync(termsFile) ? readFileSync(termsFile, "utf8").trim() : "");
      if (!termsHex) throw new Error("--terms-hash fehlt und vertrag/terms_hash.txt existiert nicht");
      const max = Number(need(opt, "max"));
      if (!Number.isInteger(max) || max <= 0) throw new Error("--max: positive ganze Zahl erwartet");
      const reviewDays = Number(opt["review-days"] ?? "14");
      if (!(reviewDays > 0)) throw new Error("--review-days: positive Zahl erwartet");
      const agreement = agreementAddress(me, prov, id);
      const vault = getAssociatedTokenAddressSync(m.mint, agreement, true, m.tokenProgram);
      const sig = await program.methods
        .initializeAgreement(
          id,
          toBaseUnits(opt.reward ?? "50", m.decimals),
          max,
          endOfDayUtc(need(opt, "deadline")),
          new BN(Math.round(reviewDays * 86400)),
          hex32(termsHex, "terms_hash")
        )
        .accountsStrict({
          employer: me,
          provider: prov,
          mint: m.mint,
          agreement,
          vault,
          tokenProgram: m.tokenProgram,
          associatedTokenProgram: ASSOCIATED_TOKEN_PROGRAM_ID,
          systemProgram: SystemProgram.programId,
        })
        .rpc();
      console.log(`Vertragsinstanz: ${agreement.toBase58()}`);
      console.log(`Treuhandkonto:   ${vault.toBase58()}`);
      console.log(`terms_hash:      ${termsHex}`);
      done(sig);
      break;
    }

    case "fund": {
      const a = await loadAgreement();
      const sig = await program.methods
        .fund(toBaseUnits(need(opt, "amount"), a.decimals))
        .accountsStrict({
          funder: me,
          agreement: a.address,
          mint: a.mint,
          vault: a.state.vault,
          funderTokenAccount: a.ata(me),
          tokenProgram: a.tokenProgram,
        })
        .rpc();
      done(sig);
      break;
    }

    case "submit": {
      const a = await loadAgreement();
      const employee = pk(need(opt, "employee"), "--employee");
      const hash = fileHash(need(opt, "evidence"));
      const employeeAta = a.ata(employee);
      const pre = [];
      if (opt["create-ata"] && !(await conn.getAccountInfo(employeeAta))) {
        pre.push(createAssociatedTokenAccountIdempotentInstruction(me, employeeAta, employee, a.mint, a.tokenProgram));
      }
      const sig = await program.methods
        .submitOnboarding(hash)
        .accountsStrict({
          provider: me,
          agreement: a.address,
          mint: a.mint,
          vault: a.state.vault,
          employeeWallet: employee,
          employeeTokenAccount: employeeAta,
          onboarding: onboardingAddress(a.address, employee),
          tokenProgram: a.tokenProgram,
          systemProgram: SystemProgram.programId,
        })
        .preInstructions(pre)
        .rpc();
      console.log(`Nachweis-Hash: ${hex(hash)}`);
      done(sig);
      break;
    }

    case "resubmit": {
      const a = await loadAgreement();
      const employee = pk(need(opt, "employee"), "--employee");
      const hash = fileHash(need(opt, "evidence"));
      const sig = await program.methods
        .resubmitOnboarding(hash)
        .accountsStrict({
          provider: me,
          agreement: a.address,
          vault: a.state.vault,
          onboarding: onboardingAddress(a.address, employee),
        })
        .rpc();
      console.log(`Nachweis-Hash: ${hex(hash)}`);
      done(sig);
      break;
    }

    case "approve":
    case "claim": {
      const a = await loadAgreement();
      const employee = pk(need(opt, "employee"), "--employee");
      const onboarding = onboardingAddress(a.address, employee);
      if (cmd === "approve") {
        // Der Auftraggeber bestaetigt nur, was er selbst als Datei vorliegen hat.
        const local = hex(fileHash(need(opt, "evidence")));
        const chain = hex((await accounts.onboarding.fetch(onboarding)).evidenceHash);
        if (local !== chain) {
          throw new Error(`Nachweis-Hash stimmt nicht ueberein.\n  Datei:      ${local}\n  Blockchain: ${chain}`);
        }
      }
      const payout = a.ata(a.state.provider);
      const pre = [];
      if (!(await conn.getAccountInfo(payout))) {
        pre.push(createAssociatedTokenAccountIdempotentInstruction(me, payout, a.state.provider, a.mint, a.tokenProgram));
      }
      const builder = cmd === "approve" ? program.methods.approveOnboarding() : program.methods.claimAfterReviewPeriod();
      const sig = await builder
        .accountsStrict({
          authority: me,
          agreement: a.address,
          mint: a.mint,
          vault: a.state.vault,
          onboarding,
          providerTokenAccount: payout,
          tokenProgram: a.tokenProgram,
        })
        .preInstructions(pre)
        .rpc();
      console.log(`Ausgezahlt: ${fromBaseUnits(a.state.rewardPerOnboarding, a.decimals)} an ${a.state.provider.toBase58()}`);
      done(sig);
      break;
    }

    case "reject": {
      const a = await loadAgreement();
      const employee = pk(need(opt, "employee"), "--employee");
      const reason = Number(need(opt, "reason"));
      if (!Number.isInteger(reason) || reason < 1 || reason > 255) throw new Error("--reason: Zahl von 1 bis 255 erwartet");
      const sig = await program.methods
        .rejectOnboarding(reason)
        .accountsStrict({
          employer: me,
          agreement: a.address,
          onboarding: onboardingAddress(a.address, employee),
        })
        .rpc();
      done(sig);
      break;
    }

    case "withdraw":
    case "close": {
      const a = await loadAgreement();
      const employerAta = a.ata(me);
      const pre = [];
      if (!(await conn.getAccountInfo(employerAta))) {
        pre.push(createAssociatedTokenAccountIdempotentInstruction(me, employerAta, me, a.mint, a.tokenProgram));
      }
      const common = {
        employer: me,
        agreement: a.address,
        mint: a.mint,
        vault: a.state.vault,
        employerTokenAccount: employerAta,
        tokenProgram: a.tokenProgram,
      };
      const builder =
        cmd === "withdraw"
          ? program.methods.withdrawUnreserved(toBaseUnits(need(opt, "amount"), a.decimals))
          : program.methods.closeAgreement();
      done(await builder.accountsStrict(common).preInstructions(pre).rpc());
      break;
    }

    case "show": {
      const a = await loadAgreement();
      const s = a.state;
      const vaultBalance = new BN((await conn.getTokenAccountBalance(s.vault)).value.amount);
      const reserved = s.rewardPerOnboarding.mul(new BN(s.pendingCount));
      const f = (v: BN) => fromBaseUnits(v, a.decimals);
      console.log(`Vertragsinstanz:   ${a.address.toBase58()}`);
      console.log(`Auftraggeber:      ${s.employer.toBase58()}`);
      console.log(`Dienstleister:     ${s.provider.toBase58()}`);
      console.log(`Mint:              ${s.mint.toBase58()}`);
      console.log(`Nummer:            ${s.agreementId.toString()}`);
      console.log(`Verguetung:        ${f(s.rewardPerOnboarding)}`);
      console.log(`Hoechstzahl:       ${s.maxOnboardings}`);
      console.log(`Einreichungsfrist: ${utc(s.submissionDeadline)}`);
      console.log(`Prueffrist:        ${s.reviewPeriodSecs.toNumber() / 86400} Tage`);
      console.log(`terms_hash:        ${hex(s.termsHash)}`);
      console.log(`Offen / bezahlt:   ${s.pendingCount} / ${s.paidCount}`);
      console.log(`Treuhandkonto:     ${f(vaultBalance)} (reserviert ${f(reserved)}, frei ${f(vaultBalance.sub(reserved))})`);
      const list = opt.employee
        ? [{ account: await accounts.onboarding.fetch(onboardingAddress(a.address, pk(opt.employee, "--employee"))) }]
        : await accounts.onboarding.all([{ memcmp: { offset: 8, bytes: a.address.toBase58() } }]);
      for (const { account: o } of list) {
        const status = STATUS[Object.keys(o.status)[0] === "submitted" ? 0 : Object.keys(o.status)[0] === "paid" ? 1 : 2];
        console.log(`\nMitarbeiter-Wallet: ${o.employeeWallet.toBase58()}`);
        console.log(`  Status:        ${status}${o.rejectReason ? ` (Grund ${o.rejectReason})` : ""}, Einreichung ${o.submissions}`);
        console.log(`  Nachweis-Hash: ${hex(o.evidenceHash)}`);
        console.log(`  eingereicht:   ${utc(o.submittedAt)}`);
        console.log(`  Prueffrist bis ${utc(o.submittedAt.add(s.reviewPeriodSecs))}, entschieden: ${utc(o.decidedAt)}`);
      }
      break;
    }

    default:
      throw new Error(`Unbekannter Befehl: ${cmd}\n\n${HELP}`);
  }
}

main().catch((e) => {
  console.error(`Fehler: ${e.message ?? e}`);
  if (e.logs) console.error(e.logs.join("\n"));
  process.exit(1);
});
