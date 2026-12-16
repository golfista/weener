// Steam's "Move Content" dialog for moves weener starts itself (user, 2026-12-10: "show the native
// thing from this window, progress bar when moving games from egs"): the first-start guide's launcher
// import moves games into Steam's library folders, and this shows them the way Steam's Storage → Move
// does. Steam's own dialog (its MoveApps component) isn't exported, so it is rebuilt from the same
// parts Steam's confirm dialog is made of (title, body, footer, OK/Cancel), with Steam's texts
// (ContentManagement_MoveApps_*), its dialog class and its progress bar classes, measured from Steam's
// code. Progress comes from Steam's move channel (SteamClient.InstallFolder.RegisterForMoveContentProgress,
// which weener feeds for Epic moves: appCalls.ts). Games move one after another, like Steam's.

import { h, useEffect, useState } from '../h';
import { call } from '../ipc';
import { findSteamParts } from '../pages/Onboarding';
import { mainWindow } from '../steam/router';
import { openSteamSettingsPage } from '../patches/settingsPage';
import { epicGame } from './state';
import { steamText as steamTextOf, t } from '../i18n';
import { trackEpicMove } from './appCalls';

/** One of Steam's own texts (translated by Steam); the English fallback only if this Steam doesn't have the token. */
function steamText(token: string, fallback: string, ...args: string[]): string {
  const s = steamTextOf('#' + token, ...args);
  if (s && !s.startsWith('#')) return s;
  let f = fallback;
  args.forEach((a, i) => (f = f.split(`%${i + 1}$s`).join(a)));
  return f;
}

// Steam's classes for this dialog and its bar (Steam UI 2026-12, its MoveApps component); a fallback
// look applies when Steam's stylesheet for them isn't loaded.
const DIALOG_CLASS = 'iUobU-cyqoo-';
const TRACK_CLASS = 'XveldNPuZGM-';
const FILL_CLASS = 'qzezjOQxGDQ-';

function Bar(props: { percent: number }) {
  const [track, setTrack] = useState<any>(null);
  const [fallback, setFallback] = useState(false);
  useEffect(() => {
    try {
      if (track && track.ownerDocument && track.ownerDocument.defaultView.getComputedStyle(track).height === '0px') setFallback(true);
    } catch {}
  }, [track]);
  const pct = Math.max(0, Math.min(100, Math.floor(props.percent)));
  return (
    <div className={TRACK_CLASS} ref={(el: any) => el && el !== track && setTrack(el)} style={fallback ? { height: 8, background: '#3d4450', borderRadius: 4, marginTop: 14, overflow: 'hidden' } : undefined}>
      <div className={FILL_CLASS} style={fallback ? { height: '100%', background: '#1a9fff', width: `${pct}%` } : { width: `${pct}%` }} />
    </div>
  );
}

interface Props {
  apps: number[];
  closeModal?: () => void;
}

function MoveContent(props: Props) {
  const parts = findSteamParts();
  const [current, setCurrent] = useState(0);
  const [percent, setPercent] = useState(0);
  const [failed, setFailed] = useState<Array<{ appId: number; eError: number }>>([]);
  const [done, setDone] = useState(false);
  useEffect(() => {
    const IF = (window as any).SteamClient && (window as any).SteamClient.InstallFolder;
    if (!IF || typeof IF.RegisterForMoveContentProgress !== 'function') return;
    const reg = IF.RegisterForMoveContentProgress((p: any) => {
      const id = Number(p && p.appid);
      const i = props.apps.indexOf(id);
      if (i < 0) return;
      if (p.eError === 20) {
        setCurrent(i);
        setPercent(Number(p.flProgress) || 0);
        return;
      }
      if (p.eError !== 0) setFailed((f) => (f.some((x) => x.appId === id) ? f : [...f, { appId: id, eError: Number(p.eError) }]));
      // this one is done (or failed): on to the next, or the end
      setPercent(0);
      if (i >= props.apps.length - 1) setDone(true);
      else setCurrent(i + 1);
    });
    return () => reg && reg.unregister && reg.unregister();
  }, []);
  if (!parts) return null;
  const g = epicGame(props.apps[current]);
  const name = (g && (g.title || g.appName)) || t('downloads.move.unknownApp', { id: props.apps[current] });
  const close = steamText('Generic_Close', 'Close');
  const cancel = () => {
    // like Steam's Cancel during a move: the games still waiting don't move; the one moving now
    // finishes (stopping a copy halfway would leave a half-copied folder), shown in Downloads
    if (!done) props.apps.slice(current + 1).forEach((appId) => void call('downloads.remove', { appId }).catch(() => {}));
    props.closeModal && props.closeModal();
  };
  let body: any;
  if (!done) body = (
    <div>
      {steamText('ContentManagement_MoveApps_Working', 'Moving content for "%1$s" ...', name)}
      <Bar percent={percent} />
    </div>
  );
  else if (!failed.length) body = <div>{steamText('ContentManagement_MoveApps_Done', 'All content has been moved.')}</div>;
  else
    body = (
      <div>
        {steamText('ContentManagement_MoveApps_Failed', 'Failed to move the following:')}
        {failed.map((f) => {
          const fg = epicGame(f.appId);
          return <div key={f.appId}>{t('downloads.move.failedLine', { name: (fg && fg.title) || t('downloads.move.unknownApp', { id: f.appId }), error: steamText(`Steam_AppUpdateError_${f.eError}`, t('downloads.move.unknownError')) })}</div>;
        })}
      </div>
    );
  return h(parts.Dialog, {
    className: DIALOG_CLASS,
    strTitle: steamText('ContentManagement_MoveApps_Title', 'Move Content'),
    strOKButtonText: steamText('ContentManagement_MoveApps_Button', 'Move'),
    bOKDisabled: true,
    strCancelButtonText: done ? close : undefined,
    bDisableBackgroundDismiss: true,
    onOK: () => {},
    onCancel: cancel,
    closeModal: props.closeModal,
    children: body,
  });
}

/**
 * Shows Steam's Move Content dialog for these Epic games' moves (already started or queued), in
 * Steam's Settings window on Storage, where Steam's own moves show it, so the main Steam window stays
 * free to use while games move (user, 2026-12-11: "show here when moving so steam client does not
 * stay locked"). Falls back to the main window if Settings doesn't open.
 */
export function showMoveContent(appIds: number[]): boolean {
  const parts = findSteamParts();
  if (!parts || !appIds.length) return false;
  appIds.forEach((id) => trackEpicMove(id));
  const show = (w: Window) => {
    try {
      void Promise.resolve(parts.show(<MoveContent apps={appIds} />, w, { strTitle: steamText('ContentManagement_MoveApps_Title', 'Move Content'), bNeverPopOut: true })).catch(() => {});
    } catch {}
  };
  void openSteamSettingsPage('/storage').then((w) => {
    const target = w || mainWindow();
    if (!target) return;
    try {
      target.focus();
    } catch {}
    show(target);
  });
  return true;
}
