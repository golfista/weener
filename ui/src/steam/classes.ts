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
  let value = fallback;
  try {
    for (const url of chunkUrls()) {
      const text = await (await fetch(url)).text();
      const m = use.exec(text);
      if (!m) continue;
      const name = m[1].replace(/[$]/g, '\\$');
      const v = new RegExp(`[,\\s;]${name}=\`([^\`]+)\``).exec(text);
      if (v) value = v[1];
      break;
    }
  } catch {}
  cache.set(id, value);
  return value;
}

/** The class Steam gives its wallet balance (the account pill and "View My Wallet"). */
export function walletBalanceClass(): Promise<string> {
  return steamClassFromCode('wallet-balance', /\{bShowEmptyBalance:[\w$]+\}=[\w$]+,[\s\S]{0,400}?className:([\w$]+)/, '_36OzmTZ5Kwo-');
}
