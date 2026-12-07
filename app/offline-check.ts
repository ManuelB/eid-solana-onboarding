// Offline-Pruefung: baut jede Anweisung des Programms gegen die IDL, ohne Netz.
// Deckt falsche Methodennamen, Kontonamen und Argumenttypen in der CLI auf.
//   npx tsx app/offline-check.ts
import * as anchor from "@anchor-lang/core";
import { BN, Program } from "@anchor-lang/core";
import { Connection, Keypair, PublicKey } from "@solana/web3.js";
import { readFileSync } from "fs";
import { join } from "path";

(async () => {
  const idl = JSON.parse(readFileSync(join(__dirname, "..", "target", "idl", "eid_onboarding.json"), "utf8"));
  const provider = new anchor.AnchorProvider(new Connection("http://127.0.0.1:1"), new anchor.Wallet(Keypair.generate()), {});
  const program = new Program(idl, provider) as Program<any>;
  const k = () => Keypair.generate().publicKey;
  const hash = Array.from(Buffer.alloc(32, 7));
  const m = program.methods;
  const built: Record<string, anchor.web3.TransactionInstruction> = {
    initializeAgreement: await m
      .initializeAgreement(new BN(1), new BN(50_000_000), 5, new BN(1_900_000_000), new BN(1_209_600), hash)
      .accountsStrict({ employer: k(), provider: k(), mint: k(), agreement: k(), vault: k(), tokenProgram: k(), associatedTokenProgram: k(), systemProgram: k() })
      .instruction(),
    fund: await m.fund(new BN(1)).accountsStrict({ funder: k(), agreement: k(), mint: k(), vault: k(), funderTokenAccount: k(), tokenProgram: k() }).instruction(),
    submitOnboarding: await m
      .submitOnboarding(hash)
      .accountsStrict({ provider: k(), agreement: k(), mint: k(), vault: k(), employeeWallet: k(), employeeTokenAccount: k(), onboarding: k(), tokenProgram: k(), systemProgram: k() })
      .instruction(),
    resubmitOnboarding: await m.resubmitOnboarding(hash).accountsStrict({ provider: k(), agreement: k(), vault: k(), onboarding: k() }).instruction(),
    approveOnboarding: await m
      .approveOnboarding()
      .accountsStrict({ authority: k(), agreement: k(), mint: k(), vault: k(), onboarding: k(), providerTokenAccount: k(), tokenProgram: k() })
      .instruction(),
    claimAfterReviewPeriod: await m
      .claimAfterReviewPeriod()
      .accountsStrict({ authority: k(), agreement: k(), mint: k(), vault: k(), onboarding: k(), providerTokenAccount: k(), tokenProgram: k() })
      .instruction(),
    rejectOnboarding: await m.rejectOnboarding(4).accountsStrict({ employer: k(), agreement: k(), onboarding: k() }).instruction(),
    withdrawUnreserved: await m
      .withdrawUnreserved(new BN(1))
      .accountsStrict({ employer: k(), agreement: k(), mint: k(), vault: k(), employerTokenAccount: k(), tokenProgram: k() })
      .instruction(),
    closeAgreement: await m
      .closeAgreement()
      .accountsStrict({ employer: k(), agreement: k(), mint: k(), vault: k(), employerTokenAccount: k(), tokenProgram: k() })
      .instruction(),
  };
  const expected: string[] = idl.instructions.map((i: any) => i.name.replace(/_(.)/g, (_: string, c: string) => c.toUpperCase())).sort();
  const got = Object.keys(built).sort();
  if (JSON.stringify(expected) !== JSON.stringify(got)) throw new Error(`IDL: ${expected}\nCLI: ${got}`);
  for (const ix of idl.instructions) {
    const name = ix.name.replace(/_(.)/g, (_: string, c: string) => c.toUpperCase());
    if (built[name].keys.length !== ix.accounts.length) throw new Error(`${name}: Kontenzahl weicht ab`);
    if (!Buffer.from(ix.discriminator).equals(built[name].data.subarray(0, 8))) throw new Error(`${name}: Discriminator weicht ab`);
  }
  if (!new PublicKey(idl.address).equals(program.programId)) throw new Error("Programm-Adresse weicht ab");
  // Kontofelder, auf die die CLI zugreift
  const fields = (n: string) => idl.types.find((t: any) => t.name === n).type.fields.map((f: any) => f.name);
  console.log("Agreement:", fields("Agreement").join(", "));
  console.log("Onboarding:", fields("Onboarding").join(", "));
  console.log(`OK: ${got.length} Anweisungen gegen die IDL gebaut (Programm ${program.programId.toBase58()})`);
})().catch((e) => { console.error(e); process.exit(1); });
