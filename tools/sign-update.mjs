// Writes a release's update.json (version, SHA-256 and size of each file) and update.json.sig
// (Ed25519 over update.json's exact bytes, base64), which epicd verifies before updating
// (epicd/src/update.rs).
//   WEENER_UPDATE_KEY="<PKCS#8 PEM>" node tools/sign-update.mjs <version> <outdir> <file>...
//   node tools/sign-update.mjs --new-key <dir>   creates a key pair: private.pem (keep secret,
//                                                 never commit) and the public key as the Rust
//                                                 array for PUBLIC_KEY in update.rs
import { createHash, createPrivateKey, createPublicKey, generateKeyPairSync, sign } from 'node:crypto';
import { mkdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';

const args = process.argv.slice(2);
if (args[0] === '--new-key') {
  const dir = args[1];
  if (!dir) throw new Error('usage: --new-key <dir>');
  mkdirSync(dir, { recursive: true });
  const { privateKey, publicKey } = generateKeyPairSync('ed25519');
  writeFileSync(join(dir, 'private.pem'), privateKey.export({ type: 'pkcs8', format: 'pem' }), { mode: 0o600 });
  // The raw 32-byte key is the last 32 bytes of the SPKI DER encoding.
  const raw = publicKey.export({ type: 'spki', format: 'der' }).subarray(-32);
  writeFileSync(join(dir, 'public.rs.txt'), `const PUBLIC_KEY: Option<[u8; 32]> = Some([${[...raw].join(', ')}]);\n`);
  console.log(`key pair written to ${dir} (private.pem stays secret; public.rs.txt goes into update.rs)`);
  process.exit(0);
}

const [version, outdir, ...files] = args;
if (!version || !outdir || !files.length) throw new Error('usage: sign-update.mjs <version> <outdir> <file>...');
const pem = process.env.WEENER_UPDATE_KEY;
if (!pem) {
  console.error('WEENER_UPDATE_KEY is not set: updates must be signed (see epicd/src/update.rs).');
  process.exit(1);
}
const key = createPrivateKey(pem);
const manifest = { version, files: {} };
for (const f of files.sort((a, b) => basename(a).localeCompare(basename(b)))) {
  const bytes = readFileSync(f);
  manifest.files[basename(f)] = { sha256: createHash('sha256').update(bytes).digest('hex'), size: statSync(f).size };
}
const bytes = Buffer.from(JSON.stringify(manifest));
const sig = sign(null, bytes, key).toString('base64');
mkdirSync(outdir, { recursive: true });
writeFileSync(join(outdir, 'update.json'), bytes);
writeFileSync(join(outdir, 'update.json.sig'), sig);
console.log(`signed update.json for ${version} (public key ${createPublicKey(key).export({ type: 'spki', format: 'der' }).subarray(-32).toString('hex').slice(0, 16)}…)`);
