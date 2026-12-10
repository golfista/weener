// Checks that Steam still loads weener's loader slot: steamclient64.dll must import Secur32
// (CLAUDE.md §3, "Steam updates"). Run after every Steam update, and in CI against a copy.
//   node tools/check-loader-slot.mjs ["C:\Program Files (x86)\Steam\steamclient64.dll"]
// Exit code 0 = Secur32 is imported; 1 = it isn't (weener would not load); 2 = can't read.
import { readFileSync } from 'node:fs';

const path = process.argv[2] || 'C:\\Program Files (x86)\\Steam\\steamclient64.dll';
let b;
try {
  b = readFileSync(path);
} catch (e) {
  console.error(`can't read ${path}: ${e.message}`);
  process.exit(2);
}

const pe = b.readUInt32LE(0x3c);
if (b.toString('latin1', pe, pe + 4) !== 'PE\0\0') {
  console.error(`${path} is not a PE file`);
  process.exit(2);
}
const sections = b.readUInt16LE(pe + 6);
const optSize = b.readUInt16LE(pe + 20);
const opt = pe + 24;
const pe32plus = b.readUInt16LE(opt) === 0x20b;
const dirs = opt + (pe32plus ? 112 : 96);
const dir = (i) => ({ rva: b.readUInt32LE(dirs + i * 8), size: b.readUInt32LE(dirs + i * 8 + 4) });
const secTable = opt + optSize;
const toOffset = (rva) => {
  for (let i = 0; i < sections; i++) {
    const s = secTable + i * 40;
    const va = b.readUInt32LE(s + 12);
    const size = Math.max(b.readUInt32LE(s + 8), b.readUInt32LE(s + 16));
    if (rva >= va && rva < va + size) return rva - va + b.readUInt32LE(s + 20);
  }
  return -1;
};
const cstr = (off) => b.toString('latin1', off, b.indexOf(0, off));

// Imports (directory 1: 20-byte descriptors, name RVA at +12) and delay imports (directory 13:
// 32-byte descriptors, name RVA at +4).
const names = (d, stride, nameAt) => {
  const out = [];
  if (!d.rva) return out;
  for (let off = toOffset(d.rva); off > 0; off += stride) {
    const nameRva = b.readUInt32LE(off + nameAt);
    if (!nameRva) break;
    out.push(cstr(toOffset(nameRva)));
  }
  return out;
};
const imports = names(dir(1), 20, 12);
const delayed = names(dir(13), 32, 4);
const has = (list) => list.some((n) => n.toLowerCase() === 'secur32.dll');

console.log(`${path}`);
console.log(`  imports: ${imports.join(', ')}`);
if (delayed.length) console.log(`  delay-loaded: ${delayed.join(', ')}`);
if (has(imports) || has(delayed)) {
  console.log(`OK: Secur32 is ${has(imports) ? 'imported' : 'delay-loaded'}, so weener's secur32.dll loads.`);
  process.exit(0);
}
console.log('NOT FOUND: steamclient64.dll no longer imports Secur32. weener will not load; pick another slot (CLAUDE.md §3).');
process.exit(1);
