// Big Picture's Settings → System → Updates (user, 2026-12-10: "can you implement weener updates here
// in big picture"): weener's own row goes into Steam's Updates group, after Steam's "Software Updates"
// (and Hardware Updates). The group is Steam's settings section { label: "Updates", children: […] }
// whose children include Steam's update row ({ strLabel }); weener adds its row (Steam's ButtonField,
// from weener's settings page) as the last child. Steam's own rows are untouched.

import type { JsxPatch } from '../steam/jsxhook';
import { SteamUpdatesRow } from '../pages/WeenerPage';

function steamText(token: string, fallback: string): string {
  const L = (window as any).LocalizationManager;
  return (L && L.m_mapTokens instanceof Map && L.m_mapTokens.get(token)) || fallback;
}

export const bigPictureUpdatesPatch: JsxPatch = {
  id: 'bigpicture-updates',
  apply(type, props, key, create) {
    if (!props || props.__weener || !Array.isArray(props.children)) return;
    if (props.label !== steamText('Settings_Updates_Header', 'Updates')) return;
    // Steam's Updates group: one of its children is Steam's update row ({ strLabel })
    if (!props.children.some((c: any) => c && c.props && 'strLabel' in c.props)) return;
    return create(type, { ...props, __weener: true, children: [...props.children, create(SteamUpdatesRow, { key: 'weener-updates' }, 'weener-updates')] }, key);
  },
};
