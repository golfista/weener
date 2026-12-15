// localStorage records that follow Steam's own per-account state (the Hidden collection, logo
// positions): Steam's browser storage is shared by every Steam account on the PC, so each record
// is kept under the signed-in Steam account (review 2026-12-15). A record from before is given to
// the first Steam account that reads it.

function steamId(): string {
  try {
    return String((window as any).App.m_CurrentUser.strSteamID || '');
  } catch {
    return '';
  }
}

/** The key for this Steam account, or null while nobody is signed in. */
export function accountKey(key: string): string | null {
  const sid = steamId();
  if (!sid || sid === '0') return null;
  const own = `${key}@${sid}`;
  try {
    const old = localStorage.getItem(key);
    if (old != null) {
      if (localStorage.getItem(own) == null) localStorage.setItem(own, old);
      localStorage.removeItem(key);
    }
  } catch {}
  return own;
}

export function readAccount<T>(key: string, fallback: T): T {
  const k = accountKey(key);
  if (!k) return fallback;
  try {
    const v = JSON.parse(localStorage.getItem(k) || 'null');
    return v == null ? fallback : v;
  } catch {
    return fallback;
  }
}

export function writeAccount(key: string, v: unknown) {
  const k = accountKey(key);
  if (!k) return;
  try {
    localStorage.setItem(k, JSON.stringify(v));
  } catch {}
}
