// Short names for Epic games in Steam's library search (user, 2026-12-09: "an automatic search tag
// for uefn and common combinations for games like rl, fn").
//
// Steam's library search matches a game's name and its `sort_as` (`display_name.includes(text) ||
// sort_as.includes(text)`). A shortcut's sort_as is the lowercased name unless set ("Sort as" in
// Properties, SetShortcutSortAs), so weener sets it to that name followed by the short names:
// "unreal editor for fortnite uefn". A–Z order doesn't change (the name comes first), and a sort_as
// the user set themselves (anything else) is left alone.

declare const SteamClient: any;

/** Common names that aren't simply initials, by lowercased title. */
const KNOWN: Record<string, string[]> = {
  fortnite: ['fn', 'fort'],
  'unreal editor for fortnite': ['uefn', 'fortnite creative'],
  "marvel's guardians of the galaxy": ['gotg'],
  'grand theft auto v': ['gta', 'gta5', 'gtav'],
  'grand theft auto v enhanced': ['gta', 'gta5', 'gtav'],
  'red dead redemption 2': ['rdr2', 'rdr'],
  'counter-strike 2': ['cs2', 'cs'],
};

const SMALL = new Set(['of', 'the', 'a', 'an', 'and', 'for', 'to', 'in', 'on']);
const ROMAN: Record<string, string> = { ii: '2', iii: '3', iv: '4', v: '5', vi: '6', vii: '7', viii: '8', ix: '9', x: '10' };

/** Steam's own default sort_as for a name: lowercased, without ®/™ and the like. */
export function plainSortAs(name: string): string {
  return name
    .toLowerCase()
    .replace(/[®™©]/g, '')
    .replace(/\s+/g, ' ')
    .trim();
}

/** The short names a title is searched by: its initials (with and without small words, numbers as
 * digits) and the known common names. */
export function searchAliases(title: string): string[] {
  const plain = plainSortAs(title);
  const out = new Set<string>(KNOWN[plain] || []);
  const words = plain
    .replace(/['’]s\b/g, '')
    .replace(/[^a-z0-9 ]+/g, ' ')
    .split(' ')
    .filter(Boolean);
  // Initials need two words besides a trailing number ("Hades II" gets none).
  const numbered = words.length > 0 && (/^\d+$/.test(words[words.length - 1]) || !!ROMAN[words[words.length - 1]]);
  if (words.length - (numbered ? 1 : 0) >= 2) {
    const initial = (w: string) => (/^\d+$/.test(w) ? w : ROMAN[w] && w.length <= 4 ? w : w[0]);
    const all = words.map(initial).join('');
    const content = words.filter((w) => !SMALL.has(w)).map(initial).join('');
    for (const a of [all, content]) if (a.length >= 2) out.add(a);
    // A numbered sequel: with the number as a digit (gta5) and without it (gta).
    const last = words[words.length - 1];
    const num = /^\d+$/.test(last) ? last : ROMAN[last];
    if (num) {
      const stem = words.slice(0, -1).filter((w) => !SMALL.has(w)).map((w) => w[0]).join('');
      if (stem.length >= 2) out.add(stem), out.add(stem + num);
    }
  }
  for (const a of [...out]) if (plain.split(' ').includes(a) || plain === a) out.delete(a);
  return [...out];
}

/**
 * Sets a shortcut's sort_as to its name plus its short names, unless the user set their own.
 * `overview`: Steam's app overview for the shortcut.
 */
export function applySearchAliases(appId: number, title: string, overview: any) {
  if (!overview || typeof overview.sort_as !== 'string') return;
  const base = plainSortAs(overview.display_name || title);
  const aliases = searchAliases(title);
  const want = aliases.length ? `${base} ${aliases.join(' ')}` : base;
  const now = overview.sort_as;
  if (now === want) return;
  // Only Steam's default or weener's earlier value (the name, then short names) is replaced.
  if (now !== base && !now.startsWith(base + ' ')) return;
  try {
    SteamClient.Apps.SetShortcutSortAs(appId, want);
  } catch {}
}
