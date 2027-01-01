// weener UI bundle — injected into Steam's SharedJSContext by epicd.
// Runs at document start (before Steam's library.js) via Page.addScriptToEvaluateOnNewDocument,
// so the element hook is in place before Steam renders its windows.

import { reportUiError } from './boot/early'; // first of all: startup errors reach epicd's log
import { installInstalledFilter } from './patches/installedFilter';
import { mobxTrace } from './debug/mobxTrace'; // first: hooks MobX before Steam creates it (debug flag only)
import { mobxRecoveries, startMobxGuard } from './steam/mobxGuard';
import { startSharingFaces } from './epic/avatars';
import { openGuide, startAddFromOutside, startOnboarding } from './pages/Onboarding';
import { applyFreeHider, hiddenByWeener, startFreeHider, unhideFree } from './epic/freeHider';
import { applyUnplayedHider, hiddenUnplayed, startUnplayedHider, unhideUnplayed } from './epic/unplayedHider';
import { claimIconPatch, startFreeClaimNotes, testClaimNotification } from './epic/freeClaimNotes';
import { testEpicToast } from './epic/friendsWindow';
import { weenerSteamNotifications } from './steam/steamNotifications';
import { showMoveContent } from './epic/moveDialog';
import { epicCloudStatus } from './epic/cloud';
import { openEpicAccountChooser } from './epic/accountChooser';
import './epic/creatorCode';
import { startControllerSupport } from './epic/controller';
import { startStoreFields, storeRecord } from './library/storeFields';
import { startFortniteOverlayPosition } from './epic/fortniteOverlay';
import { steamMenusPatch } from './patches/steamMenus';
import { applyPreorderDates, epicControllerInfoPatch, epicFeaturesPatch, epicInfoClosedPatch } from './epic/features'; // the Item Shop's Support-A-Creator prompt (watches Steam's browser)
import { call, ipcEndpoint, on } from './ipc';
import { language, loadLanguage } from './i18n';
import { acrossPcsStatus, startAcrossPcs } from './library/acrossPcs';
import { startIcons } from './library/icons';
import { bootProfile, installJsxHook, patchStats, profilePatches, registerPatch, setPatchesOff } from './steam/jsxhook';
import { waitForSteamModules } from './steam/modules';
import { steamChunkExports, steamModuleSource, steamModules } from './steam/modules';
import { openLaunchAccountWindow } from './patches/epicAccount';
import { openWeenerSettings, settingsPagePatch } from './patches/settingsPage';
import { learnSettingsButtonPatch, loadSettingsParts, settingsParts } from './steam/settingsParts';
import { syncLibrary, syncStatus } from './library/sync';
import { downloadDebug, emitDownloadComplete, emitFriendMessage, emitGameActionEnd, emitGameActionStart, emitGameActionTaskFor, installClientHooks, setEpicLaunchActions, trace as clientTrace } from './steam/clienthooks';
import { epicPlayStatusPatch, installButtonPatch, switchLabelPatch } from './patches/installButton';
import { epicBadgePatch, epicDownloadHeroPatch, epicCapsuleBadgePatch } from './patches/epicBadge';
import { storageFilterPatch } from './patches/storageFilter';
import { bigPictureUpdatesPatch } from './patches/bigPictureUpdates';
import { storageBarPatch } from './patches/storageEpic';
import { bigPictureLibraryPatch, ensureTabMasterTab } from './patches/bigPictureLibrary';
import { compatToolPatch } from './patches/compatTool';
import { libraryListPatch } from './patches/libraryList';
import { contextMenuPatch } from './patches/contextMenu';
import { propertiesPatch } from './patches/properties';
import { bigPictureTabsPatch, dlcImagePatch, gameInfoPatch, epicAssociationLinksPatch, gameSectionsPatch, playBarPatch } from './patches/gameInfo';
import { achievementsPatch } from './patches/achievements';
import { epicAccountPatch } from './patches/epicAccount';
import { dlcLinkPatch, dlcStorePatch, gameLinksPatch, steamTwinDeveloperPatch } from './patches/gameLinks';
import { startEpicAppCalls } from './epic/appCalls';
import { startEpicLaunches } from './epic/launching';
import { openEpicFriends } from './epic/friendsWindow';
import { epicChatMarkPatch, epicEmbedMenuPatch, epicInviteBlockPatch } from './epic/steamChat';
import { epicAppImagePatch } from './epic/appinfo';
import { epicInviteToChat, setEpicRequests } from './epic/steamFriendsList';
import { epicFriendsPlayRowPatch, epicFriendsViewAllPatch } from './epic/friendsPlay';
import { epicNewsFooterPatch, epicActivityPostBoxPatch, epicNewsShareLinkPatch, epicNewsVotePatch, epicNewsAppIconPatch, epicNewsReaderTwinPatch } from './epic/news';
import './epic/launcherLinks';
import { bigPictureEpicSubTabPatch } from './epic/bigPictureFriends';
import { bigPictureEpicAccountPatch, bigPictureEpicHeaderPatch } from './epic/bigPictureAccount';
import { overlayEpicFriendsPatch } from './epic/overlayFriends';
import { launchGuardState } from './epic/installs';
import { epicAccountChooserPatch } from './epic/accountChooser';
import { steamHomeUnmountGuardPatch } from './patches/steamGuards';
import { epicFriendRowPatch, epicPlatformIconPatch, epicToastPlatformPatch, epicNotificationRowPatch, epicGameGroupsPatch, epicPartyTopPatch, epicGameIconPatch, epicHoverLevelPatch, epicHoverLoaderPatch, epicFriendMenuPatch, epicStatusMenuPatch, epicAddFriendPatch, epicRequestButtonPatch, setAddFriendOpener, steamFriendsCapturePatch } from './epic/steamFriendsList';
import { openAddEpicFriendWindow } from './epic/friendsWindow';
import { allEpicGames, forceUninstalled } from './epic/state';
import { navigate } from './steam/router';
import { loadLibrary, startEpicInstalls } from './epic/installs';
import { lanDevices, startLan } from './epic/lan';
import { hiddenPage } from './steam/hiddenPage';
import { installRestartGuards, powerMenuRestartPatch, restartButtonPatch, restartSteam } from './steam/restart';

declare global {
  interface Window {
    __weener?: any;
  }
}

import { VERSION_LABEL as VERSION } from './version';

(function boot() {
  // Only in Steam's SharedJSContext. epicd registers this bundle for new documents of that target,
  // and Steam's own windows (Properties, Settings…, since Steam UI 11319541) open as new documents
  // from it: booting a second weener inside one of them broke it, so no Steam window opened
  // (2026-12-08). Those windows are blank pages opened by SharedJSContext (they have an opener).
  if (window.opener || location.protocol === 'about:' || !/steamloopback\.host$/.test(location.hostname)) return;
  // One instance per document, whichever version got there first.
  if (window.__weener && window.__weener.bootedAt) return;
  const state: any = (window.__weener = {
    version: VERSION,
    /** weener's language (Steam's): folder, locale for dates and numbers, pseudo (dev). */
    language,
    ipc: ipcEndpoint,
    call,
    on,
    stats: patchStats,
    /** Where Steam's modules came from: 'vite' (beta) or 'webpack, N modules ran' (stable client). */
    steamModules: steamModuleSource,
    sync: syncStatus,
    /** One Epic game across the person's PCs (library/acrossPcs.ts). */
    acrossPcs: acrossPcsStatus,
    clientTrace,
    downloadDebug,
    lanDevices,
    hiddenPage,
    restartSteam,
    registerPatch,
    forceUninstalled,
    allEpicGames,
    /** What epicd gave an Epic game's overview for Steam's store fields (testing). */
    storeRecord,
    navigate,
    syncLibrary,
    openEpicFriends,
    /** The free-games hider (testing): what weener hid, unhide one, run it now. */
    freeHider: { hidden: hiddenByWeener, unhide: unhideFree, apply: applyFreeHider },
    unplayedHider: { hidden: hiddenUnplayed, unhide: unhideUnplayed, apply: applyUnplayedHider },
    /** weener's entries in Steam's notification list (the bell); a sample claim entry, not kept. */
    steamNotifications: { list: weenerSteamNotifications, testClaim: testClaimNotification },
    epicInviteToChat,
    debugEpicRequests: setEpicRequests,
    openAddEpicFriendWindow,
    launchGuard: launchGuardState,
    /** Debugging: the launch account window for a game, without launching (logs the outcome). */
    testEpicToast: (epicId: string, kind?: 'message' | 'invite', platform?: string) => testEpicToast(epicId, kind, platform),
    previewLaunchChooser: (appId: number) => openLaunchAccountWindow(appId, () => console.log('[weener] preview: chosen'), () => console.log('[weener] preview: cancelled')),
    /** Debugging: Steam's exported functions whose code contains `text` (chunk index, name, size). */
    findSteamCode: (text: string) => {
      const out: string[] = [];
      steamChunkExports().forEach((m: any, i: number) => {
        for (const k of Object.keys(m)) {
          const d = Object.getOwnPropertyDescriptor(m, k);
          const v = d && d.value;
          if (typeof v !== 'function') continue;
          let s = '';
          try {
            s = Function.prototype.toString.call(v);
          } catch {
            continue;
          }
          if (s.includes(text)) out.push(i + ':' + k + ':' + s.length);
        }
      });
      return out;
    },
    profilePatches,
    bootProfile,
    mobxTrace,
    mobxRecoveries,
    openGuide,
    showMoveContent,
    epicCloudStatus,
    openEpicAccountChooser,
    openWeenerSettings,
    settingsParts,
    setPatchesOff,
    launchTest: { emitGameActionStart, emitGameActionTaskFor, emitGameActionEnd, setEpicLaunchActions, emitDownloadComplete, emitFriendMessage },
    bootedAt: Date.now(),
  });
  // Steam's language for weener's texts (its locale list is read at once; the exact name follows).
  void loadLanguage();
  // Safety net against Steam's MobX getting stuck mid-batch (Steam would stop redrawing).
  startMobxGuard();
  // weener's first-run guide (once, after Steam has settled).
  startOnboarding();
  startAddFromOutside();
  startSharingFaces();
  startFreeHider();
  startUnplayedHider();
  // Free games weener claimed, in Steam's notification list (the bell).
  startFreeClaimNotes();
  // Steam Input per Epic game from Epic's "Controller Support" tag.
  startControllerSupport();
  // Steam store data (tags, reviews, Metacritic, languages, Steam Deck rating) and size on disk in the overviews.
  startStoreFields();
  // Fortnite's overlay notifications at the bottom left, Fortnite only.
  startFortniteOverlayPosition();
  // Pre-orders' release dates for Steam's pre-purchase line; again after each library change.
  setTimeout(() => void applyPreorderDates(), 12000);
  on('library.changed', () => setTimeout(() => void applyPreorderDates(), 3000));
  // Steam's store country: prices on both stores' pages in its currency (epicd prices.rs).
  void (async () => {
    try {
      const c = await (window as any).SteamClient.User.GetIPCountry();
      if (c) await call('steam.country', { country: String(c) });
    } catch {}
  })();

  // SteamClient hooks must be in place before Steam's UI registers its callbacks.
  state.clientHooks = (window as any).localStorage?.getItem('weener.noClientHooks') ? [] : installClientHooks();

  registerPatch(steamFriendsCapturePatch);
  registerPatch(claimIconPatch);
  registerPatch(epicGameGroupsPatch);
  registerPatch(epicPartyTopPatch);
  registerPatch(epicFriendRowPatch);
  registerPatch(epicPlatformIconPatch);
  registerPatch(epicToastPlatformPatch);
  registerPatch(epicNotificationRowPatch);
  registerPatch(epicNewsFooterPatch);
  registerPatch(epicNewsShareLinkPatch);
  registerPatch(epicNewsVotePatch);
  registerPatch(epicNewsAppIconPatch);
  registerPatch(epicNewsReaderTwinPatch);
  registerPatch(epicFriendsPlayRowPatch);
  registerPatch(epicFriendsViewAllPatch);
  registerPatch(steamMenusPatch);
  registerPatch(epicAssociationLinksPatch);
  registerPatch(epicFeaturesPatch);
  // Steam's controller screen: an Epic game's controller support info, not "shortcut".
  registerPatch(epicControllerInfoPatch);
  // Restart Steam, left of Steam's announcements (applies weener's shared shortcut ids, §10).
  registerPatch(restartButtonPatch);
  // ...and in Big Picture's Power menu, before Exit Steam.
  registerPatch(powerMenuRestartPatch);
  registerPatch(epicDownloadHeroPatch);
  registerPatch(epicInfoClosedPatch);
  registerPatch(epicActivityPostBoxPatch);
  registerPatch(epicGameIconPatch);
  registerPatch(epicChatMarkPatch);
  registerPatch(epicAppImagePatch);
  registerPatch(epicInviteBlockPatch);
  registerPatch(epicEmbedMenuPatch);
  registerPatch(epicHoverLevelPatch);
  registerPatch(epicHoverLoaderPatch);
  registerPatch(epicFriendMenuPatch);
  registerPatch(epicStatusMenuPatch);
  registerPatch(bigPictureEpicSubTabPatch);
  registerPatch(bigPictureEpicHeaderPatch);
  registerPatch(bigPictureEpicAccountPatch);
  registerPatch(overlayEpicFriendsPatch);
  registerPatch(epicAccountChooserPatch);
  registerPatch(steamHomeUnmountGuardPatch);
  registerPatch(epicAddFriendPatch);
  registerPatch(epicRequestButtonPatch);
  setAddFriendOpener(openAddEpicFriendWindow);
  // weener's settings: a page of Steam's Settings (the WEENER tab is gone; user, 2026-12-09).
  registerPatch(settingsPagePatch);
  registerPatch(learnSettingsButtonPatch);
  registerPatch(installButtonPatch);
  registerPatch(switchLabelPatch);
  // The status beside it (Update Queued, Updating, Patching…), like a Steam game's.
  registerPatch(epicPlayStatusPatch);
  registerPatch(libraryListPatch);
  registerPatch(contextMenuPatch);
  registerPatch(achievementsPatch);
  registerPatch(epicAccountPatch);
  registerPatch(gameSectionsPatch);
  registerPatch(playBarPatch);
  registerPatch(gameLinksPatch);
  registerPatch(steamTwinDeveloperPatch);
  registerPatch(dlcImagePatch);
  registerPatch(dlcStorePatch);
  registerPatch(dlcLinkPatch);
  registerPatch(bigPictureTabsPatch);
  registerPatch(gameInfoPatch);
  registerPatch(propertiesPatch);
  registerPatch(epicBadgePatch);
  registerPatch(epicCapsuleBadgePatch);
  registerPatch(storageFilterPatch);
  registerPatch(bigPictureUpdatesPatch);
  registerPatch(storageBarPatch);
  registerPatch(bigPictureLibraryPatch);
  // Properties → Compatibility for Epic games: the Proton choice is weener's (Linux; compatTool.ts)
  registerPatch(compatToolPatch);

  waitForSteamModules()
    .then((mods) => {
      installJsxHook(mods.jsxRuntime);
      state.react = mods.React.version;
      state.readyAt = Date.now();
      console.log(`[weener] ${VERSION} ready (React ${mods.React.version})`);
      // Said again until epicd hears it (its way in can arrive a moment after the UI at Steam's start).
      const hello = (tries = 0) => call('hello', { ui: VERSION }, 5000).catch(() => tries < 30 && setTimeout(() => hello(tries + 1), 1000));
      hello();
      // Steam's settings controls for weener's Settings page, once Steam has run its chunks.
      setTimeout(() => void loadSettingsParts(), 5000);
      // Keep Steam's library in step with the Epic library: now, and whenever it changes.
      startEpicInstalls();
      // Steam's local network game transfer, Change Device and Install on <device> (lan.ts).
      startLan();
      // A desktop shortcut or controller layout for an Epic game still waiting for its shared id asks
      // to restart Steam first (restart.ts).
      installRestartGuards();
      // Steam's Installed / Ready to play filters count only installed Epic games (installedFilter.ts).
      installInstalledFilter();
      // The Epic account linked to this Steam account becomes active at Steam's start (epicd applies
      // it once per Steam start; weener's Settings → "Use … with <Steam account>").
      const steamLogin = (tries = 0) => {
        const sid = String(((window as any).App && (window as any).App.m_CurrentUser && (window as any).App.m_CurrentUser.strSteamID) || '');
        if (!sid) return void (tries < 60 && setTimeout(() => steamLogin(tries + 1), 2000));
        call('accounts.steamLogin', { steamId: sid }, 120000).catch(() => {});
      };
      steamLogin();
      startEpicAppCalls();
      // Each PC's copy of an Epic game together: one row, collections in step (acrossPcs.ts).
      startAcrossPcs();
      // TabMaster's Epic Games tab on the Deck/Linux, once (bigPictureLibrary.ts)
      setTimeout(() => ensureTabMasterTab(), 30000);
      // List icons without a Steam restart (icons.ts).
      startIcons();
      startEpicLaunches();
      // weener's own view of the library first (downloads, installs, Play), then Steam's shortcuts.
      // A change that arrives during a sync runs one more sync after it instead of being dropped
      // (an account added mid-sync left its games out until the next change).
      let syncing = false;
      let again = false;
      const resync = () => {
        if (syncing) return void (again = true);
        syncing = true;
        loadLibrary()
          .catch(() => {})
          .then(() => syncLibrary())
          .then(() => loadLibrary())
          .catch((e) => console.error('[weener] sync failed', e))
          .finally(() => {
            syncing = false;
            if (again) {
              again = false;
              resync();
            }
          });
      };
      on('library.changed', resync);
      // Art can change at the source without any library change (new Steam/SteamGridDB art).
      setInterval(resync, 6 * 3600 * 1000);
      const waitForStores = setInterval(() => {
        const w: any = window;
        // collectionsFromStorage, not userCollections: the latter also builds a per-type
        // collection that only exists once the Library page has been shown, and throws before.
        let ready = false;
        try {
          ready = !!(w.appStore && w.collectionStore && w.collectionStore.collectionsFromStorage && w.collectionStore.collectionsFromStorage.size);
        } catch {}
        if (ready) {
          clearInterval(waitForStores);
          resync();
        }
      }, 1000);
    })
    .catch((e) => {
      state.error = String(e);
      console.error('[weener] boot failed', e);
      // into epicd.log, with what was found of Steam's modules
      const m: any = steamModules();
      reportUiError('boot', `${String((e && e.message) || e)} (modules found: ${m ? 'all' : 'not all'}, chunks loaded: ${steamChunkExports().length}, Steam UI: ${String((window as any).__STEAM_UI_VERSION__ || (window as any).CLSTAMP || (document.documentElement && document.documentElement.getAttribute('data-steamui-version')) || '?')})`);
    });
})();
