// Steam Deck probe: on an open Properties → Compatibility page, the dropdown's options, then picks one
// (window.__pick: the option's data, '' = Default) through the dropdown's own onChange.
(async () => {
  const d = SteamUIStore.WindowStore.GamepadUIMainWindowInstance.BrowserWindow.document;
  const el = [...d.querySelectorAll('*')].find((e) => e.children.length === 0 && /^(Default \(|Proton|ULWGL|GE-Proton|Steam Linux)/.test((e.textContent || '').trim()));
  if (!el) return 'no dropdown';
  const fiberKey = Object.keys(el).find((k) => k.startsWith('__reactFiber'));
  let f = el[fiberKey];
  let props = null;
  for (let i = 0; f && i < 40; i++, f = f.return) {
    const p = f.memoizedProps;
    if (p && Array.isArray(p.rgOptions) && typeof p.onChange === 'function') { props = p; break; }
  }
  if (!props) return 'no props';
  const options = props.rgOptions.map((o) => [o.data, o.label]);
  const pick = window.__pick;
  if (pick === undefined) return { options, selected: props.selectedOption, weener: !!props.__weenerCompat };
  const opt = props.rgOptions.find((o) => o.data === pick);
  props.onChange(opt);
  await new Promise((r) => setTimeout(r, 1500));
  return { picked: opt && opt.label, settings: (await __weener.call('gameSettings.get', {}))['fe6c485736bc4ed48c835290ce48099b'] };
})()
