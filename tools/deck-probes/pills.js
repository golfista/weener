// Steam Deck probe: weener settings in Big Picture, the account pills' arrows next to a Steam button,
// and the page scrolled to them (its scroll container's scrollTop; never scrollIntoView).
(() => {
  const d = SteamUIStore.WindowStore.GamepadUIMainWindowInstance.BrowserWindow.document;
  const arrows = [...d.querySelectorAll('[aria-label^="Move"]')];
  const steamBtn = [...d.querySelectorAll('button, .DialogButton')].find((b) => /Check for updates/i.test(b.textContent || ''));
  let box = arrows[0];
  while (box && box !== d.body && !(box.scrollHeight > box.clientHeight + 4 && /(auto|scroll)/.test(getComputedStyle(box).overflowY))) box = box.parentElement;
  if (box && arrows[0]) box.scrollTop += arrows[0].getBoundingClientRect().top - 300;
  return {
    arrows: arrows.length,
    arrowClass: arrows[0] && String(arrows[0].className).slice(0, 120),
    steamClass: steamBtn && String(steamBtn.className).slice(0, 120),
    arrowTag: arrows[0] && arrows[0].tagName,
  };
})()
