// Support-A-Creator in the Fortnite Item Shop (user, 2026-12-08; CLAUDE.md 2.7b). When fortnite.com's
// Item Shop opens in Steam's browser:
//   - with "apply automatically" on: the saved code is applied if the account supports someone
//     else (epicd sac.rs, fortnite.com's own requests; epicd also refreshes it daily);
//   - otherwise, the first time and then once a week: Steam's own dialog offers a code (the saved
//     one, else golfista), editable, with a tick to remember it and apply it automatically.
// Nothing is applied without the person's Apply or their saved setting.

import { h, useState } from '../h';
import { call } from '../ipc';
import { mainWindow } from '../steam/router';
import { DEFAULT_CREATOR_CODE, Tick, findSteamParts } from '../pages/Onboarding';

const WEEK = 7 * 24 * 3600;
const SHOP = /^https:\/\/www\.fortnite\.com\/(?:[a-z]{2}(?:-[a-z]{2,4})?\/)?item-shop(?:[/?#]|$)/i;

let lastUrl = '';
let busy = false;
let autoCheckedAt = 0;

function browser(): any {
  return (window as any).MainWindowBrowserManager;
}

function reloadShop() {
  try {
    const m = browser();
    if (m && SHOP.test(String(m.m_URL || ''))) m.LoadURL(m.m_URL);
  } catch {}
}

function Prompt(props: { closeModal?: () => void; code: string }) {
  const parts = findSteamParts();
  const [code, setCode] = useState(props.code);
  const [remember, setRemember] = useState(true);
  const [msg, setMsg] = useState('');
  if (!parts) return null;
  const apply = async () => {
    const c = code.trim();
    if (!c) return props.closeModal && props.closeModal();
    setMsg('Applying…');
    try {
      await call('sac.apply', { code: c });
      if (remember) {
        await call('settings.set', { key: 'creatorCode', value: c });
        await call('settings.set', { key: 'creatorCodeAuto', value: true });
      }
      props.closeModal && props.closeModal();
      reloadShop();
    } catch (e: any) {
      setMsg(String((e && e.message) || e));
    }
  };
  return h(parts.Dialog, {
    strTitle: 'Support a creator',
    strDescription: 'Your Item Shop purchases can support a creator.',
    strOKButtonText: 'Apply',
    onOK: () => void apply(),
    strCancelButtonText: 'Not now',
    onCancel: () => props.closeModal && props.closeModal(),
    bOKDisabled: !code.trim(),
    children: h(
      'div',
      { style: { fontSize: 14, color: '#b8bcbf' } },
      h(
        'div',
        { style: { display: 'flex', alignItems: 'center', gap: 12, padding: '6px 0' } },
        h('span', { style: { width: 110 } }, 'Creator code'),
        h('input', { className: 'DialogInput DialogInputPlaceholder DialogTextInputBase', style: { width: 240 }, value: code, placeholder: 'Creator code', onChange: (e: any) => setCode(e.target.value) }),
      ),
      h('div', { style: { fontSize: 13, color: '#8b929a', marginLeft: 122 } }, 'Code "golfista" supports weener directly! #ad'),
      h(Tick, { checked: remember, label: 'Remember it and apply it automatically (refreshed so it doesn’t expire)', onChange: setRemember }),
      msg ? h('div', { style: { fontSize: 12, color: '#8b929a' } }, msg) : null,
    ),
  });
}

async function onShopOpened() {
  if (busy) return;
  busy = true;
  try {
    const s: any = (await call('settings.get').catch(() => null)) || {};
    const code = String(s.creatorCode || '').trim();
    if (s.creatorCodeAuto && code) {
      // Already saved: make sure the account still supports it (at most every 10 minutes).
      if (Date.now() - autoCheckedAt < 600_000) return;
      autoCheckedAt = Date.now();
      const r: any = await call('sac.current').catch(() => null);
      if (r && String(r.creator || '').toLowerCase() !== code.toLowerCase()) {
        await call('sac.apply', { code }).catch(() => {});
        reloadShop();
      }
      return;
    }
    const now = Math.floor(Date.now() / 1000);
    if (s.creatorCodeAskedAt && now - Number(s.creatorCodeAskedAt) < WEEK) return;
    const parts = findSteamParts();
    const w = mainWindow();
    if (!parts || !w) return;
    await call('settings.set', { key: 'creatorCodeAskedAt', value: now }).catch(() => {});
    // Its own window (like Steam's survey prompt): the Item Shop stays usable behind it.
    void Promise.resolve(parts.show(h(Prompt, { code: code || DEFAULT_CREATOR_CODE }), w, { strTitle: 'Support a creator', bForcePopOut: true, popupWidth: 620, popupHeight: 360 })).catch(() => {});
  } finally {
    busy = false;
  }
}

setInterval(() => {
  try {
    const m = browser();
    const url = String((m && m.m_URL) || '');
    if (url === lastUrl) return;
    lastUrl = url;
    if (SHOP.test(url)) void onShopOpened();
  } catch {}
}, 1500);
