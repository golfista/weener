// Where the account pills sit (user, 2026-12-15: "there needs to be a setting to hide egs, and
// rearange orders in the settings", "also big picture, to hide the pfp in there and reorg too"):
// whether the Epic pill shows, and whether it sits before or after Steam's own, in the desktop
// title bar and in Big Picture's header. Roblox's pill joins this order in a later version.

import { useEffect, useState } from '../h';
import { call, on } from '../ipc';

export type Pill = { id: 'epic' | 'steam' | 'roblox'; show: boolean };
/** The pills weener knows now (Roblox's joins in a later version). */
const KNOWN: Pill['id'][] = ['epic', 'steam'];
let pills: Pill[] = [
  { id: 'epic', show: true },
  { id: 'steam', show: true },
];
let showEpic = true;
let epicAfterSteam = false;
/** Whether the Epic balance shows in the pill, its menu and Big Picture's account page
 *  (user, 2026-12-15: "add options to not show balance on egs"). */
let showBalance = true;
/** The stored list, completed with any pill it doesn't name yet (Steam's always shows). */
function normalize(list: any): Pill[] {
  const out: Pill[] = [];
  for (const x of Array.isArray(list) ? list : []) if (x && KNOWN.includes(x.id) && !out.some((o) => o.id === x.id)) out.push({ id: x.id, show: x.id === 'steam' ? true : x.show !== false });
  for (const id of KNOWN) if (!out.some((o) => o.id === id)) out.push({ id, show: true });
  return out;
}
function derive() {
  const e = pills.findIndex((x) => x.id === 'epic');
  const st = pills.findIndex((x) => x.id === 'steam');
  showEpic = pills[e] ? pills[e].show : true;
  epicAfterSteam = e > st;
}
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((cb) => {
  try {
    cb();
  } catch {}
});

function loadPills(tries = 0) {
call('settings.get')
  .then((s: any) => {
    // the first version kept two switches: they become the list
    pills = normalize(
      s && Array.isArray(s.pills)
        ? s.pills
        : s && s.epicPillAfterSteam === true
          ? [{ id: 'steam', show: true }, { id: 'epic', show: s.epicPill !== false }]
          : [{ id: 'epic', show: !(s && s.epicPill === false) }, { id: 'steam', show: true }],
    );
    showBalance = !(s && s.epicShowBalance === false);
    derive();
    notify();
  })
  // the bridge isn't ready yet: ask again (review 2026-12-15)
  .catch(() => tries < 10 && setTimeout(() => loadPills(tries + 1), 3000));
}
loadPills();
on('settings.changed', (c: any) => {
  if (!c) return;
  if (c.key === 'epicShowBalance') {
    showBalance = c.value !== false;
    notify();
    return;
  }
  if (c.key !== 'pills') return;
  pills = normalize(c.value);
  derive();
  notify();
});

/** Whether the Epic balance shows. */
export function epicBalanceShown(): boolean {
  return showBalance;
}

/** The pills in their order, each with whether it shows. */
export function pillList(): Pill[] {
  return pills.map((x) => ({ ...x }));
}

/** Saves a new order / ticks. */
export function savePills(list: Pill[]) {
  pills = normalize(list);
  derive();
  notify();
  return call('settings.set', { key: 'pills', value: pills }).catch(() => loadPills(9));
}

/** Redraws the component when the pills change. */
export function usePillList(): Pill[] {
  usePillPrefs();
  return pillList();
}

export function pillPrefs(): { showEpic: boolean; epicAfterSteam: boolean } {
  return { showEpic, epicAfterSteam };
}

/** The prefs, redrawing the component when they change. */
export function usePillPrefs(): { showEpic: boolean; epicAfterSteam: boolean } {
  const [, bump] = useState(0);
  useEffect(() => {
    const cb = () => bump((n: number) => n + 1);
    listeners.add(cb);
    return () => void listeners.delete(cb);
  }, []);
  return pillPrefs();
}
