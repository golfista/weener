// weener's translations: one folder per language in locales/ (English, `en`, is the source), small JSON
// files by area inside it. See locales/README.md.
//
//   node tools/locales.mjs build   merges every language into ui/src/locales.gen.json (the UI bundle reads it)
//   node tools/locales.mjs check   compares every language with English: missing texts (warnings, English is
//                                  shown instead), texts English doesn't have and placeholders that differ (errors)
//   node tools/locales.mjs check es   one language only; `--strict` makes missing texts errors too
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const dir = path.join(root, 'locales');
const out = path.join(root, 'ui', 'src', 'locales.gen.json');

/** { lang: { area: object } } read from locales/<lang>/<area>.json */
function readAll() {
  const all = {};
  for (const lang of fs.readdirSync(dir).sort()) {
    const ld = path.join(dir, lang);
    if (!fs.statSync(ld).isDirectory()) continue;
    all[lang] = {};
    for (const f of fs.readdirSync(ld).sort()) {
      if (!f.endsWith('.json')) continue;
      const file = path.join(ld, f);
      try {
        all[lang][f.slice(0, -5)] = JSON.parse(fs.readFileSync(file, 'utf8'));
      } catch (e) {
        throw new Error(`${path.relative(root, file)}: not valid JSON (${e.message})`);
      }
    }
  }
  if (!all.en) throw new Error('locales/en is missing (English is the source)');
  return all;
}

/** Flattens { a: { b: "x" } } to { "a.b": "x" }. */
function flat(obj, prefix = '', acc = {}) {
  for (const [k, v] of Object.entries(obj || {})) {
    const key = prefix ? `${prefix}.${k}` : k;
    if (v && typeof v === 'object' && !Array.isArray(v)) flat(v, key, acc);
    else acc[key] = v;
  }
  return acc;
}

const placeholders = (s) => [...String(s).matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort().join(',');
// "x_one" / "x_other" (and a language's other plural forms: _zero _two _few _many) belong to the key "x"
const PLURAL = /_(zero|one|two|few|many|other)$/;

function build() {
  const all = readAll();
  fs.writeFileSync(out, JSON.stringify(all));
  const n = Object.keys(flat(all.en)).length;
  console.log(`locales: ${Object.keys(all).join(', ')} (${n} English texts) → ${path.relative(root, out)}`);
}

function check(only, strict) {
  const all = readAll();
  const en = flat(all.en);
  let errors = 0;
  for (const lang of Object.keys(all)) {
    if (lang === 'en' || (only && lang !== only)) continue;
    const tr = flat(all[lang]);
    const missing = [];
    const enBases = new Set(Object.keys(en).map((k) => k.replace(PLURAL, '')));
    for (const k of Object.keys(en)) {
      const base = k.replace(PLURAL, '');
      // a plural form English has (x_one) may be covered by the language's own forms of the same key
      const has = k in tr || (PLURAL.test(k) && Object.keys(tr).some((t) => t.replace(PLURAL, '') === base));
      if (!has || tr[k] === '') missing.push(k);
    }
    for (const [k, v] of Object.entries(tr)) {
      const base = k.replace(PLURAL, '');
      if (!(k in en) && !enBases.has(base)) {
        console.log(`  ✗ ${lang}: "${k}" isn't in English (renamed or removed?)`);
        errors++;
        continue;
      }
      const src = en[k] ?? en[`${base}_other`] ?? '';
      if (v !== '' && placeholders(v) !== placeholders(src)) {
        console.log(`  ✗ ${lang}: "${k}" has {${placeholders(v)}} but English has {${placeholders(src)}}`);
        errors++;
      }
    }
    const done = Object.keys(en).length - missing.length;
    console.log(`${lang}: ${done} of ${Object.keys(en).length} texts translated${missing.length ? `, ${missing.length} missing (English is shown)` : ''}`);
    for (const k of missing.slice(0, 40)) console.log(`  · missing ${k}`);
    if (missing.length > 40) console.log(`  · … and ${missing.length - 40} more`);
    if (strict) errors += missing.length;
  }
  if (errors) {
    console.log(`${errors} problem(s)`);
    process.exit(1);
  }
}

const [cmd, ...rest] = process.argv.slice(2);
try {
  if (cmd === 'build') build();
  else if (cmd === 'check') check(rest.find((a) => !a.startsWith('--')), rest.includes('--strict'));
  else {
    console.log('usage: node tools/locales.mjs build | check [lang] [--strict]');
    process.exit(2);
  }
} catch (e) {
  console.error(String(e.message || e));
  process.exit(1);
}
