// A small loading circle like Steam's, for "adding an account" wherever it shows (user, 2026-12-12:
// "while adding the account, it should show a loading circle in the setup prompt and inside of weener
// add account settings, and everywhere it shows to add an account"). SVG with its own animation, so it
// spins in any Steam window without a stylesheet.

import { h } from '../h';
import { t } from '../i18n';

export function Spinner(props: { size?: number; color?: string }) {
  const s = props.size || 16;
  return h(
    'svg',
    { width: s, height: s, viewBox: '0 0 24 24', role: 'progressbar', 'aria-label': t('library.loading'), style: { flex: 'none', verticalAlign: 'middle' } },
    h('circle', { cx: 12, cy: 12, r: 9.5, fill: 'none', stroke: 'rgba(255,255,255,0.18)', strokeWidth: 3 }),
    h(
      'path',
      { d: 'M12 2.5a9.5 9.5 0 0 1 9.5 9.5', fill: 'none', stroke: props.color || '#1a9fff', strokeWidth: 3, strokeLinecap: 'round' },
      h('animateTransform', { attributeName: 'transform', type: 'rotate', from: '0 12 12', to: '360 12 12', dur: '0.8s', repeatCount: 'indefinite' }),
    ),
  );
}
