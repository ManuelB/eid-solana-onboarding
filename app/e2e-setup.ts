// Nur fuer den lokalen Test (scripts/e2e-local.sh): legt einen Test-Mint mit
// 6 Dezimalstellen an und schreibt dem Auftraggeber 1000 Einheiten gut.
import { createMint, getOrCreateAssociatedTokenAccount, mintTo } from "@solana/spl-token";
import { Connection, Keypair } from "@solana/web3.js";
import { readFileSync } from "fs";

const load = (path: string) => Keypair.fromSecretKey(Uint8Array.from(JSON.parse(readFileSync(path, "utf8"))));

(async () => {
  const conn = new Connection(process.env.ANCHOR_PROVIDER_URL!, "confirmed");
  const employer = load(process.argv[2]);
  const mint = await createMint(conn, employer, employer.publicKey, null, 6);
  const ata = await getOrCreateAssociatedTokenAccount(conn, employer, mint, employer.publicKey);
  await mintTo(conn, employer, mint, ata.address, employer, 1_000_000_000);
  console.log(mint.toBase58());
})();
