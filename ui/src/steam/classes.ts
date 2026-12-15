import { steamChunkExports } from './modules';
// Steam class names that only exist as constants inside Steam's code (no exported style object,
// nothing rendered yet to copy from). Found by code pattern in Steam's own chunks (CLAUDE.md §1.3:
// find targets by pattern), with the value captured from the current client as the fallback.

const cache = new Map<string, string>();

function chunkUrls(): string[] {
  return [...new Set(performance.getEntriesByType('resource').map((e) => e.name).filter((u) => /\/(chunk~[^/?]+\.js|library\.js)(\?|$)/.test(u)))];
}

/**
 * The class a piece of Steam's code uses: `use` captures the constant's name in the code
 * (`className:<name>`), and the constant's value (`<name>=\`…\``) is read from the same chunk.
 */
export async function steamClassFromCode(id: string, use: RegExp, fallback: string): Promise<string> {
  const known = cache.get(id);
  if (known) return known;
  try {
    for (const url of chunkUrls()) {
      const text = await chunkText(url);
      const m = use.exec(text);
      if (!m) continue;
      const name = m[1].replace(/[$]/g, '\\$');
      const v = new RegExp(`[,\\s;]${name}=\`([^\`]+)\``).exec(text);
      if (v) {
        cache.set(id, v[1]);
        return v[1];
      }
      break;
    }
  } catch {}
  // not found (yet): the fallback for now, and nothing kept, so a later call looks again (at boot
  // Steam's chunks may not be listed yet; review 2026-12-15)
  return fallback;
}

/** Each chunk's text is fetched once while classes are looked up (the lookups share it). */
const chunkTexts = new Map<string, Promise<string>>();
function chunkText(url: string): Promise<string> {
  let t = chunkTexts.get(url);
  if (!t) {
    t = fetch(url).then((r) => r.text());
    chunkTexts.set(url, t);
    t.catch(() => chunkTexts.delete(url));
  }
  return t;
}
setInterval(() => chunkTexts.clear(), 120000);

/** Looks a class up now and again a few times until Steam's code has it; `got` is called when found. */
export function learnSteamClass(id: string, use: RegExp, fallback: string, got: (c: string) => void) {
  const delays = [0, 5000, 20000, 60000, 180000];
  const attempt = (i: number) =>
    void steamClassFromCode(id, use, fallback).then((c) => {
      if (cache.has(id)) got(c);
      else if (i + 1 < delays.length) setTimeout(() => attempt(i + 1), delays[i + 1]);
    });
  setTimeout(() => attempt(0), 0);
}

/** Steam's account menu "label: <blue name>" classes (row and name), from its "View my account" item. */
export const LABEL_ROW_USE = /className:([\w$]+),children:[\w$]+\(`#Menu_ViewMyAccount`/;
export const LABEL_NAME_USE = /#Menu_ViewMyAccount`,\(0,[\w$]+\.jsx\)\(`div`,\{className:([\w$]+)/;
export const WALLET_BALANCE_USE = /\{bShowEmptyBalance:[\w$]+\}=[\w$]+,[\s\S]{0,400}?className:([\w$]+)/;

/** The class Steam gives its wallet balance (the account pill and "View My Wallet"). */
export function walletBalanceClass(): Promise<string> {
  return steamClassFromCode('wallet-balance', /\{bShowEmptyBalance:[\w$]+\}=[\w$]+,[\s\S]{0,400}?className:([\w$]+)/, '_36OzmTZ5Kwo-');
}

/**
 * One of Steam's style maps (a CSS module's `{ avatarHolder: "<hash>", … }`) found among the modules
 * Steam has run, by the names it must contain; null when none is found. The hashes differ between
 * Steam builds (stable Steam's avatar classes aren't the beta's; second PC, 2026-12-13), so weener
 * reads them where Steam exports them and keeps the values captured from the beta as fallbacks.
 * Only own properties are read.
 */
const styleMaps = new Map<string, Record<string, string> | null>();
/** When a map wasn't found: looked for again at most every 5 s (callers run on every render). */
const styleMissAt = new Map<string, number>();
export function steamStyleMap(names: string[]): Record<string, string> | null {
  const key = names.join(',');
  const known = styleMaps.get(key);
  if (known) return known;
  const missed = styleMissAt.get(key);
  if (missed && Date.now() - missed < 5000) return null;
  const isMap = (o: any) => {
    if (!o || typeof o !== 'object') return false;
    for (const n of names) {
      const d = Object.getOwnPropertyDescriptor(o, n);
      if (!d || typeof d.value !== 'string') return false;
    }
    return true;
  };
  for (const m of steamChunkExports()) {
    if (isMap(m)) return styleMaps.set(key, m as any), m as any;
    for (const k of Object.keys(m)) {
      const d = Object.getOwnPropertyDescriptor(m, k);
      if (d && isMap(d.value)) return styleMaps.set(key, d.value), d.value;
    }
  }
  styleMissAt.set(key, Date.now());
  return null;
}

/** Steam's avatar frame classes (avatarHolder, avatar, avatarStatus) for this Steam build. */
export function steamAvatarClasses(): { holder: string; avatar: string; status: string } {
  const m = steamStyleMap(['avatarHolder', 'avatar', 'avatarStatus']);
  return { holder: (m && m.avatarHolder) || 'smhvevvCFp8-', avatar: (m && m.avatar) || 'SZjygYPGg9E-', status: (m && m.avatarStatus) || 'EeWmhKXgAF8-' };
}
