// weener's texts in Steam's language (locales/README.md). Every text weener shows comes from
// locales/<lang>/<area>.json, merged at build time into locales.gen.json (tools/locales.mjs build).
//
//   t('settings.balance.label')                 a text
//   t('downloads.from', { name: 'Shiroko' })    with a {name} placeholder
//   tn('freegames.claimed', 3)                  a plural: freegames.claimed_one / _other ({count} is set)
//   steamText('#Button_Cancel')                 one of Steam's own texts (already translated by Steam)
//   asSteamToken('deck.protondb_gold')          a weener text as a Steam token, for Steam components that take tokens
//
// The language is Steam's own (Settings → Interface → Language); a text a language doesn't have yet is shown in
// English. Call t() when drawing, not at module load (the language is read at start-up).
// Dev: localStorage `weener.lang` = "es" (any folder) or "pseudo" (English made longer and bracketed, to spot
// untranslated texts and cut-off layouts) overrides Steam's language after a UI reload.
import all from './locales.gen.json';

type Tree = { [k: string]: string | Tree };
type Leaves<T, P extends string = ''> = {
  [K in keyof T & string]: T[K] extends string ? `${P}${K}` : Leaves<T[K], `${P}${K}.`>;
}[keyof T & string];
type PluralBase<K> = K extends `${infer B}_${'zero' | 'one' | 'two' | 'few' | 'many' | 'other'}` ? B : never;

/** Every text id English has (a typo is a type error). */
export type TKey = Leaves<(typeof all)['en']>;
/** Ids that have plural forms (`x_one`, `x_other` → `x`). */
export type PKey = PluralBase<TKey>;
type Vars = Record<string, string | number>;

const tables = all as unknown as Record<string, Record<string, Tree>>;

/** Steam's language names (SteamClient.Settings.GetCurrentLanguage) → weener's folder, and the locale for dates and numbers. */
const STEAM: Record<string, [folder: string, intl: string]> = {
  english: ['en', 'en-US'],
  latam: ['es', 'es-419'],
  spanish: ['es', 'es-ES'],
  german: ['de', 'de-DE'],
  french: ['fr', 'fr-FR'],
  italian: ['it', 'it-IT'],
  portuguese: ['pt', 'pt-PT'],
  brazilian: ['pt-BR', 'pt-BR'],
  russian: ['ru', 'ru-RU'],
  polish: ['pl', 'pl-PL'],
  japanese: ['ja', 'ja-JP'],
  koreana: ['ko', 'ko-KR'],
  schinese: ['zh-CN', 'zh-CN'],
  tchinese: ['zh-TW', 'zh-TW'],
  turkish: ['tr', 'tr-TR'],
  ukrainian: ['uk', 'uk-UA'],
  dutch: ['nl', 'nl-NL'],
  swedish: ['sv', 'sv-SE'],
  danish: ['da', 'da-DK'],
  norwegian: ['no', 'nb-NO'],
  finnish: ['fi', 'fi-FI'],
  czech: ['cs', 'cs-CZ'],
  hungarian: ['hu', 'hu-HU'],
  romanian: ['ro', 'ro-RO'],
  greek: ['el', 'el-GR'],
  bulgarian: ['bg', 'bg-BG'],
  thai: ['th', 'th-TH'],
  vietnamese: ['vi', 'vi-VN'],
  indonesian: ['id', 'id-ID'],
  malay: ['ms', 'ms-MY'],
};

let folder = 'en';
let intl = 'en-US';
let pseudo = false;
const flatCache = new Map<string, Map<string, string>>();

function flatten(lang: string): Map<string, string> {
  let m = flatCache.get(lang);
  if (m) return m;
  m = new Map();
  const walk = (o: Tree, p: string) => {
    for (const [k, v] of Object.entries(o || {})) typeof v === 'string' ? m!.set(p + k, v) : walk(v, p + k + '.');
  };
  walk((tables[lang] || {}) as Tree, '');
  flatCache.set(lang, m);
  return m;
}

/** The folder for a language code, falling back from "pt-BR" to "pt", and to English. */
function folderFor(code: string): string {
  if (tables[code]) return code;
  const base = code.split('-')[0];
  return tables[base] ? base : 'en';
}

function apply(steamName: string | undefined, localeHint?: string) {
  const s = steamName && STEAM[steamName];
  if (s) [folder, intl] = [folderFor(s[0]), s[1]];
  else if (localeHint) [folder, intl] = [folderFor(localeHint), localeHint];
}

// Start-up: Steam's locale list is there at once ("en", "es-419"…); the exact language name follows.
try {
  const L: any = (window as any).LocalizationManager;
  const first = L && Array.isArray(L.m_rgLocalesToUse) ? String(L.m_rgLocalesToUse[0] || '') : '';
  if (first) apply(undefined, first);
} catch {}
try {
  const over = localStorage.getItem('weener.lang');
  if (over === 'pseudo') pseudo = true;
  else if (over) [folder, intl] = [folderFor(over), over];
} catch {}

/** Reads Steam's language setting (once, at start-up; Steam restarts when it changes). */
export async function loadLanguage(): Promise<void> {
  try {
    if (localStorage.getItem('weener.lang')) return;
  } catch {}
  try {
    const name = await (window as any).SteamClient?.Settings?.GetCurrentLanguage?.();
    if (typeof name === 'string') apply(name);
  } catch {}
}

/** weener's language folder now ("en", "es"…) and the locale for dates and numbers ("es-419"). */
export function language(): { folder: string; locale: string; pseudo: boolean } {
  return { folder, locale: pseudo ? 'en-US' : intl, pseudo };
}

function fill(s: string, vars?: Vars): string {
  if (!vars) return s;
  return s.replace(/\{(\w+)\}/g, (m, k) => (k in vars ? String(vars[k]) : m));
}

const PSEUDO: Record<string, string> = { a: 'á', e: 'é', i: 'í', o: 'ó', u: 'ú', A: 'Á', E: 'É', I: 'Í', O: 'Ó', U: 'Ú', n: 'ñ', c: 'ç' };
function pseudoOf(s: string): string {
  // accents (placeholders kept), then ~35% longer: what a longer language does to the layout
  const body = s.replace(/(\{\w+\})|([aeiouAEIOUnc])/g, (m, ph, ch) => ph || PSEUDO[ch] || m);
  return '⟦' + body + ' ' + '·'.repeat(Math.max(1, Math.round(s.length * 0.35))) + '⟧';
}

function lookup(key: string): string | undefined {
  const v = folder === 'en' ? undefined : flatten(folder).get(key);
  return v !== undefined && v !== '' ? v : flatten('en').get(key);
}

/** A text by its id, in Steam's language (English when the language doesn't have it yet). */
export function t(key: TKey, vars?: Vars): string {
  const s = lookup(key);
  if (s === undefined) return key;
  return fill(pseudo ? pseudoOf(s) : s, vars);
}

/** A text with a number in it, in the right plural form for the language ({count} is the number, formatted). */
export function tn(key: PKey, count: number, vars?: Vars): string {
  let cat = 'other';
  try {
    cat = new Intl.PluralRules(language().locale).select(count);
  } catch {}
  const s = lookup(`${key}_${cat}`) ?? lookup(`${key}_other`) ?? lookup(key);
  if (s === undefined) return key;
  return fill(pseudo ? pseudoOf(s) : s, { count: formatNumber(count), ...vars });
}

/** One of Steam's own texts ("#Button_Cancel"), translated by Steam into every language it has. */
export function steamText(token: string, ...args: (string | number)[]): string {
  try {
    const L: any = (window as any).LocalizationManager;
    // LocalizeString(token, silent): its second parameter isn't an argument, and Steam's %1$s placeholders
    // stay in the text: filled here
    const s = L && L.LocalizeString ? L.LocalizeString(token, true) : undefined;
    if (typeof s === 'string' && s) return s.replace(/%(\d+)\$s/g, (m, n) => (args[Number(n) - 1] !== undefined ? String(args[Number(n) - 1]) : m));
  } catch {}
  return token;
}

/** A weener text as a token in Steam's own table ("#weener_deck.valve"), for Steam components that take tokens.
 *  `variant` names one filled-in version ("gold") when the same text is used with different values at once. */
export function asSteamToken(key: TKey, vars?: Vars, variant?: string): string {
  const token = 'weener_' + key + (variant ? '_' + variant : '');
  try {
    const L: any = (window as any).LocalizationManager;
    const map = L && L.m_mapTokens instanceof Map ? (L.m_mapTokens as Map<string, string>) : null;
    const text = t(key, vars);
    if (map && map.get(token) !== text) map.set(token, text);
  } catch {}
  return '#' + token;
}

export function formatNumber(n: number, opts?: Intl.NumberFormatOptions): string {
  try {
    return new Intl.NumberFormat(language().locale, opts).format(n);
  } catch {
    return String(n);
  }
}

export function formatDate(d: Date | number, opts?: Intl.DateTimeFormatOptions): string {
  try {
    return new Intl.DateTimeFormat(language().locale, opts).format(d);
  } catch {
    return new Date(d).toDateString();
  }
}
