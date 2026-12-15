//! Epic store pages in Steam's browser get Steam's "IN LIBRARY" bar (user, 2026-12-08), like a
//! Steam store page for a game you own:
//! - owned on Epic (weener's library): "… is already in your library" with Play Now (through
//!   Steam: steam://rungameid of the Epic game's shortcut) or Install, and the Epic hours;
//! - owned on Steam: "You already own … on Steam" with Play on Steam;
//! - owned on both: both buttons.
//!
//! epicd watches the page targets of Steam's browser; on an Epic product page (…/p/<slug>) it
//! finds the game (by the slug weener cached from Epic's catalog, else by the page title), asks
//! Steam's UI whether the Steam library has the same game, and adds the bar to the page.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::state::State;

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn slug_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://store.epicgames.com/")?;
    let i = rest.find("p/")?;
    if i > 0 && !rest[..i].ends_with('/') {
        return None;
    }
    Some(rest[i + 2..].split(['/', '?', '#']).next()?.to_string()).filter(|s| !s.is_empty())
}

/// The library game for a store slug: from the cached store links, else by title.
fn find_game(state: &State, slug: &str, page_title: &str) -> Option<Value> {
    let lib: Value = std::fs::read_to_string(state.library_file()).ok().and_then(|t| serde_json::from_str(&t).ok())?;
    let games = lib["games"].as_array()?;
    let links = state.data_dir.join("links");
    for g in games {
        let Some(app) = g["appName"].as_str() else { continue };
        let file = links.join(format!("{}.json", crate::launch::file_name(app)));
        let store = std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["store"].as_str().map(str::to_string));
        if store.as_deref().and_then(slug_of).as_deref() == Some(slug) {
            return Some(g.clone());
        }
    }
    let t = norm(page_title.split(['|', '-']).next().unwrap_or(page_title));
    if t.is_empty() {
        return None;
    }
    if let Some(g) = games.iter().find(|g| g["title"].as_str().is_some_and(|x| norm(x) == t)) {
        return Some(g.clone());
    }
    // An edition's page (".../skull-and-bones--deluxe-edition", "Skull and Bones Deluxe Edition")
    // for the base game the library lists ("skull-and-bones", "SKULL AND BONES™"): the game whose
    // store slug, or name, the page's starts with; the longest wins. bo's Skull and Bones claim found
    // nothing to install (2026-12-13).
    let mut best: Option<(usize, &Value)> = None;
    for g in games {
        let Some(app) = g["appName"].as_str() else { continue };
        let file = links.join(format!("{}.json", crate::launch::file_name(app)));
        let gslug = std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["store"].as_str().and_then(slug_of));
        let by_slug = gslug.filter(|s| s.len() >= 4 && slug.starts_with(&format!("{s}-"))).map(|s| s.len());
        let by_title = g["title"].as_str().map(norm).filter(|x| x.len() >= 4 && t.starts_with(x.as_str())).map(|x| x.len());
        if let Some(n) = by_slug.max(by_title) {
            if best.is_none_or(|(m, _)| n > m) {
                best = Some((n, g));
            }
        }
    }
    best.map(|(_, g)| g.clone())
}

const BAR: &str = r#"(function(info){
  // On Epic's page, in Epic's own look: copies of the purchase box's button (same size, font,
  // rounding) placed right above it ("In Library" / "Buy Now" / "Get"), blue like Epic's primary
  // button; the hours under them. Without that button: a card at the top in the same style.
  var id='weener-in-library';var old=document.getElementById(id);if(old)old.remove();
  function anchor(){
    var re=/^(In Library|Buy Now|Get|Pre-Purchase|Add To Cart|Coming Soon|Owned)$/i;
    var bs=[].slice.call(document.querySelectorAll('button')).filter(function(x){var r=x.getBoundingClientRect();return r.width>150&&re.test((x.textContent||'').trim())});
    return bs[0]||null;
  }
  function place(){
    if(document.getElementById(id))return false;
    var btn=anchor();
    var box=document.createElement('div');box.id=id;
    if(btn){
      var host=btn.parentElement;
      box.style.cssText='display:flex;flex-direction:column;gap:10px;margin-bottom:10px;width:'+btn.getBoundingClientRect().width+'px';
      info.buttons.forEach(function(b,i){
        var c=btn.cloneNode(true);c.removeAttribute('disabled');c.removeAttribute('aria-disabled');c.removeAttribute('data-testid');
        var primary=i===info.buttons.length-1;
        c.style.background=primary?'#26bbff':'rgba(255,255,255,.15)';c.style.color=primary?'#101014':'#fff';c.style.borderColor='transparent';c.style.opacity='1';c.style.cursor='pointer';var h=Math.max(btn.offsetHeight,40)+'px';c.style.setProperty('height',h,'important');c.style.setProperty('min-height',h,'important');
        var label=c.querySelector('span:last-child')||c;label.textContent=b.label;
        [].slice.call(c.querySelectorAll('svg')).forEach(function(s){s.remove()});
        c.onclick=function(e){e.preventDefault();e.stopPropagation();location.href=b.href;};
        box.appendChild(c);
      });
      var note=document.createElement('div');note.style.cssText='font-size:13px;color:rgba(255,255,255,.65);text-align:center';
      note.textContent=info.buttons.map(function(b){return b.note}).join(' · ');box.appendChild(note);
      host.parentElement.insertBefore(box,host);return true;
    }
    var main=document.querySelector('main');if(!main)return false;
    box.style.cssText='box-sizing:border-box;margin:24px auto 8px;max-width:1440px;width:calc(100% - 48px);padding:20px 24px;border-radius:12px;background:#202024;border:1px solid rgba(255,255,255,.08);font-family:Inter,"Helvetica Neue",Arial,sans-serif;color:#fff';
    box.innerHTML='<div style="font-size:18px;font-weight:600;margin-bottom:12px">'+info.headline+'</div>'+info.buttons.map(function(b,i){var pr=i===info.buttons.length-1;return '<a href="'+b.href+'" style="display:inline-flex;align-items:center;justify-content:center;min-width:180px;height:44px;margin-right:12px;padding:0 20px;border-radius:10px;'+(pr?'background:#26bbff;color:#101014':'background:rgba(255,255,255,.15);color:#fff')+';font-size:14px;font-weight:600;text-decoration:none">'+b.label+'</a>'}).join('');
    // In the page's own content column: the block the game's title starts, its left edge and
    // width (the page's content width), so the card lines up with the page.
    var h=main.querySelector('h1');
    if(h){
      var hr=h.getBoundingClientRect(),col=h,c=h;
      while((c=c.parentElement)&&c!==main){var r=c.getBoundingClientRect();if(Math.abs(r.left-hr.left)<2&&r.width>=col.getBoundingClientRect().width)col=c;}
      var cr=col.getBoundingClientRect(),mr=main.getBoundingClientRect();
      box.style.margin='24px 0 8px '+Math.round(cr.left-mr.left)+'px';box.style.width=Math.round(cr.width)+'px';box.style.maxWidth='none';
    }
    main.insertBefore(box,main.firstChild);return true;
  }
  // The store is a React page that rebuilds its content: put the buttons back whenever they go.
  if(window.__weenerBarObs)window.__weenerBarObs.disconnect();
  place();
  var obs=new MutationObserver(function(){if(!document.getElementById(id))place();});
  obs.observe(document.documentElement,{childList:true,subtree:true});window.__weenerBarObs=obs;
})"#;

fn hours(secs_or_min: f64) -> String {
    format!("{:.1} hrs on record", secs_or_min)
}

/// What Steam's library knows about a title: `{ appid, minutes }` of a non-shortcut app.
fn steam_copy(state: &State, title: &str) -> Option<(u64, f64)> {
    let session = state.session()?;
    let expr = format!(
        "(()=>{{try{{const n=s=>String(s||'').replace(/[^0-9a-z]/gi,'').toLowerCase();const t={};const a=(appStore.allApps||[]).find(o=>o.app_type===1&&n(o.display_name)===t);return a?JSON.stringify({{appid:a.appid,minutes:a.minutes_playtime_forever||0}}):'';}}catch(e){{return ''}}}})()",
        serde_json::to_string(&norm(title)).unwrap_or_default()
    );
    let r = state.cdp.call("Runtime.evaluate", json!({ "expression": expr, "returnByValue": true }), Some(&session)).ok()?;
    let v: Value = serde_json::from_str(r["result"]["value"].as_str()?).ok()?;
    Some((v["appid"].as_u64()?, v["minutes"].as_f64().unwrap_or(0.0)))
}

fn shortcut_id(state: &State, app: &str) -> Option<u64> {
    let s: Value = crate::sys::read_json_or_bak(&state.data_dir.join("shortcuts.json"))?;
    let map = if s["map"].is_object() { &s["map"] } else { &s };
    map[app]["appId"].as_u64()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn bar_for(state: &State, url: &str, page_title: &str) -> Option<Value> {
    let slug = slug_of(url)?;
    let epic = find_game(state, &slug, page_title);
    let title = epic.as_ref().and_then(|g| g["title"].as_str().map(str::to_string)).unwrap_or_else(|| page_title.split(['|']).next().unwrap_or("").trim().to_string());
    let steam = if title.is_empty() { None } else { steam_copy(state, &title) };
    let mut buttons = Vec::new();
    if let Some(g) = &epic {
        if let Some(id) = shortcut_id(state, g["appName"].as_str().unwrap_or_default()) {
            let installed = !g["installed"].is_null();
            let secs = g["epicPlaytime"].as_f64().unwrap_or(0.0);
            let label = match (installed, steam.is_some()) {
                (true, true) => "Play Epic version",
                (true, false) => "Play Now",
                (false, true) => "Install Epic version",
                (false, false) => "Install",
            };
            let href = if installed { format!("steam://rungameid/{}", (id << 32) | 0x0200_0000) } else { format!("steam://install/{id}") };
            buttons.push(json!({ "label": label, "href": href, "note": if secs > 0.0 { hours(secs / 3600.0) } else { "Epic Games".to_string() } }));
        }
    }
    if let Some((appid, minutes)) = steam {
        buttons.insert(0, json!({ "label": "Play on Steam", "href": format!("steam://rungameid/{appid}"), "note": if minutes > 0.0 { hours(minutes / 60.0) } else { "Steam".to_string() } }));
    }
    if buttons.is_empty() {
        return None;
    }
    let t = esc(&title);
    let headline = match (epic.is_some(), steam.is_some()) {
        (true, true) => format!("{t} is in your library on Steam and Epic Games"),
        (true, false) => format!("{t} is already in your library"),
        _ => format!("You already own {t} on Steam"),
    };
    Some(json!({ "headline": headline, "buttons": buttons }))
}

/// Epic's "Is Epic Games Launcher installed?" box after a purchase or a free claim becomes
/// Steam's way (user, 2026-12-08): one Install button, made from Epic's own primary button, that
/// asks epicd (`window.__weenerInstallAsk`, read by the watcher) to bring the new games into
/// Steam's library and open Steam's install dialog for each.
const PURCHASE: &str = r#"(function(){
  // epicd runs this every few seconds: once it's in, each run just looks again. The page's change
  // watcher alone missed the box (2026-12-13: loaded, yet the box stayed Epic's).
  if(window.__weenerPurchaseFix){try{window.__weenerPurchaseFix();}catch(e){}return;}
  function txt(n){return (n&&n.textContent||'').replace(/\s+/g,' ').trim();}
  function fix(){
    // The box: by role when it has one, else the nearest block around its heading that holds
    // its buttons (Epic's markup has no stable classes).
    var ds=[].slice.call(document.querySelectorAll('[role="dialog"],[aria-modal="true"]'));
    [].forEach.call(document.querySelectorAll('h1,h2,h3,h4,div,span,p'),function(h){
      if(h.children.length>2||!/Is Epic Games Launcher installed/i.test(txt(h))||txt(h).length>80)return;
      var c=h;for(var k=0;k<8&&c&&c.querySelectorAll('button,a').length<2;k++)c=c.parentElement;
      if(c&&ds.indexOf(c)<0)ds.push(c);
    });
    for(var i=0;i<ds.length;i++){
      var d=ds[i];if(d.__weenerDone)continue;
      if(!/Epic Games Launcher/i.test(txt(d)))continue;
      var btns=[].slice.call(d.querySelectorAll('button,a')).filter(function(b){return /launcher|installed/i.test(txt(b));});
      if(!btns.length)continue;
      d.__weenerDone=1;window.__weenerPurchased=Date.now();
      var h=[].slice.call(d.querySelectorAll('h1,h2,h3,h4')).filter(function(x){return /Launcher/i.test(txt(x));})[0];
      if(h)h.textContent='Ready to install';
      var ps=[].slice.call(d.querySelectorAll('p,span,div')).filter(function(x){return x.children.length===0&&/need Epic Games Launcher/i.test(txt(x));});
      if(ps[0])ps[0].textContent='It’s in your Steam library. Install it now, like any Steam game.';
      var primary=btns.filter(function(b){return /get launcher/i.test(txt(b));})[0]||btns[0];
      var nb=primary.cloneNode(true);nb.removeAttribute('href');nb.removeAttribute('target');nb.id='weener-install';
      var label=[].slice.call(nb.querySelectorAll('*')).concat([nb]).filter(function(x){return [].some.call(x.childNodes,function(c){return c.nodeType===3&&c.textContent.trim();});})[0];
      function say(t){if(label){[].forEach.call(label.childNodes,function(c){if(c.nodeType===3&&c.textContent.trim())c.textContent=t;});}}
      say('Install');
      nb.addEventListener('click',function(e){e.preventDefault();e.stopPropagation();if(nb.__asked)return;nb.__asked=1;window.__weenerInstallAsk=Date.now();say('Opening Steam’s install…');nb.style.opacity='0.7';},true);
      primary.parentNode.insertBefore(nb,primary);
      btns.forEach(function(b){b.style.display='none';});
      if(btns.length>1&&btns[0].parentNode)btns[0].parentNode.style.gridTemplateColumns='1fr';
    }
  }
  // Epic's pages change all the time: look again at most every 300 ms after a change.
  window.__weenerPurchaseFix=fix;
  var pending=0;new MutationObserver(function(){if(!pending)pending=setTimeout(function(){pending=0;fix();},300);}).observe(document.documentElement,{childList:true,subtree:true});fix();
})()"#;

/// Epic's checkout (a same-site frame, `/checkout`, inside the store page) and its "+ Creator Code"
/// (user, 2026-12-08; CLAUDE.md 2.7b). With the saved code applied automatically, weener opens that
/// field and enters the code once per checkout. Otherwise one button, "Support weener on EGS!" (a
/// copy of Epic's own Creator Code button), enters golfista when clicked. Only that field is
/// touched, never anything about payment. Argument: { auto, code }.
const CHECKOUT: &str = r#"(function(cfg){
  function txt(n){return (n&&n.textContent||'').replace(/\s+/g,' ').trim();}
  var f=[].slice.call(document.querySelectorAll('iframe')).filter(function(x){return /\/checkout/.test(x.src||'');})[0];
  var d=null,w=null;try{d=f&&f.contentDocument;w=f&&f.contentWindow;}catch(e){}
  if(!d||!w||!d.body)return 'no checkout';
  function field(){return [].slice.call(d.querySelectorAll('input')).filter(function(i){return /creator code/i.test(i.placeholder||i.getAttribute('aria-label')||'');})[0];}
  function opener(){return [].slice.call(d.querySelectorAll('button')).filter(function(b){return txt(b)==='Creator Code'&&!b.__weener;})[0];}
  function fill(code,done){
    var i=field();
    if(!i){var b=opener();if(!b)return;b.click();}
    var tries=0;(function put(){
      var i=field();if(!i){if(++tries<20)setTimeout(put,150);return;}
      var set=Object.getOwnPropertyDescriptor(w.HTMLInputElement.prototype,'value').set;
      i.focus();set.call(i,code);i.dispatchEvent(new w.Event('input',{bubbles:true}));i.dispatchEvent(new w.Event('change',{bubbles:true}));i.blur();
      if(done)done();
    })();
  }
  if(d.__weenerSac)return 'done';
  if(cfg.auto&&cfg.code){
    if(!opener()&&!field())return 'waiting';
    d.__weenerSac=1;fill(cfg.code);return 'filled';
  }
  if(d.getElementById('weener-sac'))return 'button';
  var b=opener();if(!b)return 'waiting';
  var nb=b.cloneNode(true);nb.id='weener-sac';nb.__weener=1;
  var label=[].slice.call(nb.querySelectorAll('*')).concat([nb]).filter(function(x){return [].some.call(x.childNodes,function(c){return c.nodeType===3&&c.textContent.trim();});})[0];
  if(label){[].forEach.call(label.childNodes,function(c){if(c.nodeType===3&&c.textContent.trim())c.textContent='Support weener on EGS!';});}
  nb.style.marginLeft='8px';
  nb.addEventListener('click',function(e){e.preventDefault();e.stopPropagation();d.__weenerSac=1;fill('golfista',function(){nb.remove();});},true);
  b.parentNode.insertBefore(nb,b.nextSibling);
  return 'button';
})"#;

/// An Epic product page: the same game's Steam price and reviews, above Epic's buy button (user,
/// 2026-12-08). Argument: prices::steam_for's answer.
const STEAM_ON_EPIC: &str = r#"(function(p){
  if(!p||document.getElementById('weener-steam-price'))return;
  function txt(n){return (n&&n.textContent||'').replace(/\s+/g,' ').trim();}
  var buy=[].slice.call(document.querySelectorAll('button,a')).filter(function(b){return /^(Buy Now|Get|In Library|Pre-Purchase|Add to Cart)$/i.test(txt(b));})[0];
  if(!buy)return;
  var box=document.createElement('a');box.id='weener-steam-price';box.href=p.url;
  box.style.cssText='display:block;margin:0 0 12px;padding:10px 12px;border-radius:8px;background:rgba(255,255,255,0.06);color:inherit;text-decoration:none;font-size:14px;line-height:1.5';
  function esc(s){return String(s==null?'':s).replace(/[&<>"]/g,function(c){return {'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[c];});}
  var price=p.free?'Free':esc(p.price||'');var off=p.discount?(' <span style="background:#4c6b22;color:#beee11;padding:0 6px;border-radius:3px;font-size:12px">-'+Number(p.discount)+'%</span>'):'';
  var rev=p.reviewLabel?('<div style="opacity:.7;font-size:12px">'+esc(p.reviewLabel)+(p.count?(' · '+Number(p.percent)+'% of '+Number(p.count).toLocaleString('en-US')+' reviews'):'')+'</div>'):'';
  box.innerHTML='<div style="display:flex;justify-content:space-between;gap:8px"><span>Also on Steam</span><span>'+price+off+'</span></div>'+rev;
  var at=buy;for(var k=0;k<3&&at.parentElement&&at.parentElement.children.length===1;k++)at=at.parentElement;
  at.parentElement.insertBefore(box,at);
})"#;

/// A Steam store page: the same game on the Epic Games Store as one of Steam's own purchase boxes
/// ("Buy <game> on the Epic Games Store", Steam's price / discount block and button classes).
/// Argument: { name, price, original, discount, url }.
const EPIC_ON_STEAM: &str = r#"(function(p){
  if(!p||document.getElementById('weener-epic-price'))return;
  var first=document.querySelector('.game_area_purchase_game_wrapper, #game_area_purchase .game_area_purchase_game');
  if(!first)return;
  function esc(s){return String(s||'').replace(/[&<>"]/g,function(c){return {'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[c];});}
  var price=p.discount?('<div class="discount_block game_purchase_discount"><div class="discount_pct">-'+Number(p.discount)+'%</div><div class="discount_prices"><div class="discount_original_price">'+esc(p.original)+'</div><div class="discount_final_price">'+esc(p.price)+'</div></div></div>'):('<div class="game_purchase_price price">'+esc(p.price)+'</div>');
  var w=document.createElement('div');w.className='game_area_purchase_game_wrapper';w.id='weener-epic-price';
  w.innerHTML='<div class="game_area_purchase_game"><h1>Buy '+esc(p.name)+' on the Epic Games Store</h1><div class="game_purchase_action"><div class="game_purchase_action_bg">'+price+'<div class="btn_addtocart"><a class="btn_blue_steamui btn_medium" href="'+esc(p.url)+'"><span>View on Epic</span></a></div></div></div></div>';
  first.parentNode.insertBefore(w,first.nextSibling);
})"#;

fn is_steam_app(url: &str) -> bool {
    url.starts_with("https://store.steampowered.com/app/")
}

/// The saved creator code and whether it's applied automatically (settings.json).
fn creator_settings(state: &State) -> Value {
    let s: Value = std::fs::read_to_string(state.data_dir.join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    let code = s["creatorCode"].as_str().unwrap_or("").trim().to_string();
    json!({ "auto": s["creatorCodeAuto"].as_bool() == Some(true) && !code.is_empty(), "code": code })
}

/// Games a purchase or claim just brought, found by `find_new_games` (when it ran, and the
/// names); the lock is held while a search runs, so Install waits for the one the box started.
static NEW_GAMES: std::sync::Mutex<Option<(std::time::Instant, Vec<String>)>> = std::sync::Mutex::new(None);

/// Right after a purchase or claim (Epic's post-purchase box appeared): refresh the library at
/// once, and again every few seconds until the new games appear (Epic can take a moment), so
/// they show in Steam's library like a Steam purchase does, without waiting for the hourly check.
fn find_new_games(state: &Arc<State>, page_url: &str, page_title: &str) -> Vec<String> {
    let mut slot = NEW_GAMES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, names)) = slot.as_ref() {
        // An empty answer counts too: Install pressed after the box's search found nothing new
        // (already owned) used to run the whole search again.
        if at.elapsed() < Duration::from_secs(60) {
            return names.clone();
        }
    }
    // The purchase spent Epic wallet / Epic Rewards money: the balance in Steam's top bar follows
    // at once, and again shortly after (Epic's wallet service can lag the purchase by a moment).
    crate::wallet::refresh_async(state.clone(), Duration::ZERO);
    {
        let st = state.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(8));
            crate::wallet::refresh_async(st, Duration::ZERO);
        });
    }
    let names = |lib: &Value| -> Vec<(String, bool)> { lib["games"].as_array().into_iter().flatten().filter_map(|g| g["appName"].as_str().map(|a| (a.to_string(), !g["installed"].is_null()))).collect() };
    let before: std::collections::HashSet<String> = names(&crate::rpc::read_library(state)).into_iter().map(|(a, _)| a).collect();
    // The page's game already in the library (another signed-in account owns it, as with a free game
    // claimed on a second account): nothing new will appear, so one refresh (it registers the new
    // owner) is enough; waiting for a new game kept Install on "Opening Steam's install…" for two
    // minutes (bo's Skull and Bones, 2026-12-13).
    let already = slug_of(page_url).and_then(|s| find_game(state, &s, page_title)).and_then(|g| g["appName"].as_str().map(str::to_string)).is_some_and(|a| before.contains(&a));
    let mut new: Vec<String> = Vec::new();
    for i in 0..(if already { 1 } else { 8 }) {
        if i > 0 {
            std::thread::sleep(Duration::from_secs(4));
        }
        let Ok((lib, changed)) = crate::rpc::refresh_library_diff(state) else { continue };
        if changed {
            // (performance review 2026-12-15: a refresh that found nothing new emits nothing)
            state.emit("library.changed", lib.clone());
        }
        new = names(&lib).into_iter().filter(|(a, installed)| !installed && !before.contains(a)).map(|(a, _)| a).collect();
        if !new.is_empty() {
            break;
        }
    }
    crate::log(&format!("store: purchase brought {} new game(s)", new.len()));
    *slot = Some((std::time::Instant::now(), new.clone()));
    new
}

/// After Install in Epic's post-purchase box: the new games (waiting for the search the box
/// started), then Steam's install dialog for them. A purchase that brings no new game (already
/// owned) installs the page's game if it isn't.
fn install_purchased(state: &Arc<State>, page_url: &str, page_title: &str) {
    let mut new = find_new_games(state, page_url, page_title);
    if new.is_empty() {
        if let Some(g) = slug_of(page_url).and_then(|s| find_game(state, &s, page_title)) {
            if g["installed"].is_null() {
                new.extend(g["appName"].as_str().map(str::to_string));
            }
        }
    }
    *NEW_GAMES.lock().unwrap_or_else(|e| e.into_inner()) = None;
    crate::log(&format!("store: install after purchase: {} game(s)", new.len()));
    state.emit("store.installPurchased", json!({ "appNames": new }));
}

fn eval(state: &State, session: &str, expr: &str) -> Value {
    state.cdp.call("Runtime.evaluate", json!({ "expression": expr, "returnByValue": true }), Some(session)).ok().map(|r| r["result"]["value"].clone()).unwrap_or(Value::Null)
}

fn is_epic_store(url: &str) -> bool {
    url.starts_with("https://store.epicgames.com/") || url.starts_with("https://www.epicgames.com/store/")
}

/// Watches Steam's browser: Epic product pages get the bar once per page address, and Epic store
/// pages get the post-purchase Install. (Epic Games Launcher links opened inside Steam's browser
/// are caught by the UI, ui/src/epic/launcherLinks.ts, and handled by `links.open`.)
pub fn start(state: Arc<State>) {
    std::thread::spawn(move || {
        // Per page address: the bar's contents (worked out once).
        let mut infos: HashMap<String, Option<Value>> = HashMap::new();
        // Per page address: the other store's price (null: the game isn't there).
        // (a "not there" answer is kept ten minutes, not for the whole run: it can be a failed lookup; review 2026-12-15)
        let mut prices: HashMap<String, (std::time::Instant, Value)> = HashMap::new();
        let mut tick: u64 = 0;
        loop {
            std::thread::sleep(Duration::from_millis(500));
            tick += 1;
            if state.cdp.is_closed() {
                return;
            }
            let Ok(targets) = state.cdp.call("Target.getTargets", json!({}), None) else { continue };
            for t in targets["targetInfos"].as_array().into_iter().flatten() {
                let (Some(id), Some(url)) = (t["targetId"].as_str(), t["url"].as_str()) else { continue };
                let kind = t["type"].as_str().unwrap_or_default();
                // A Steam store page: the Epic Games Store's price for the same game (once per address).
                if is_steam_app(url) && kind == "page" && tick % 3 == 0 {
                    let entry = prices.get(url).filter(|(at, v)| !v.is_null() || at.elapsed() < Duration::from_secs(600)).map(|(_, v)| v.clone());
                    if entry.as_ref().is_some_and(|v| v.is_null()) {
                        continue; // not on the Epic store
                    }
                    let Ok(a) = state.cdp.call("Target.attachToTarget", json!({ "targetId": id, "flatten": true }), None) else { continue };
                    let Some(session) = a["sessionId"].as_str() else { continue };
                    let info = match entry {
                        Some(v) => v,
                        None => {
                            let name = eval(&state, session, "(document.getElementById('appHubAppName')||{}).textContent||''");
                            let name = name.as_str().unwrap_or("").trim().to_string();
                            let mut v = if name.is_empty() { Value::Null } else { crate::prices::epic_for(&name) };
                            if !v.is_null() {
                                v["name"] = json!(name);
                            }
                            if !name.is_empty() {
                                prices.insert(url.to_string(), (std::time::Instant::now(), v.clone()));
                            }
                            v
                        }
                    };
                    if !info.is_null() && info["url"].is_string() {
                        eval(&state, session, &format!("{EPIC_ON_STEAM}({info})"));
                    }
                    let _ = state.cdp.call("Target.detachFromTarget", json!({ "sessionId": session }), None);
                    continue;
                }
                if !(is_epic_store(url) && (kind == "page" || kind == "iframe") && tick % 3 == 0) {
                    continue;
                }
                let Ok(a) = state.cdp.call("Target.attachToTarget", json!({ "targetId": id, "flatten": true }), None) else { continue };
                let Some(session) = a["sessionId"].as_str() else { continue };
                {
                    // Post-purchase box, and its Install click.
                    eval(&state, session, PURCHASE);
                    let flags = eval(&state, session, "(function(){var r={ask:window.__weenerInstallAsk||0,bought:window.__weenerPurchased||0};window.__weenerInstallAsk=0;window.__weenerPurchased=0;return r;})()");
                    if flags["bought"].as_f64().unwrap_or(0.0) > 0.0 {
                        let (st, u, title) = (state.clone(), url.to_string(), t["title"].as_str().unwrap_or_default().to_string());
                        std::thread::spawn(move || {
                            find_new_games(&st, &u, &title);
                        });
                    }
                    if flags["ask"].as_f64().unwrap_or(0.0) > 0.0 {
                        let (st, u, title) = (state.clone(), url.to_string(), t["title"].as_str().unwrap_or_default().to_string());
                        std::thread::spawn(move || install_purchased(&st, &u, &title));
                    }
                    // Epic's checkout frame: the creator code field.
                    if kind == "page" {
                        eval(&state, session, &format!("{CHECKOUT}({})", creator_settings(&state)));
                    }
                    // An Epic product page: the Steam price and reviews of the same game.
                    if kind == "page" && slug_of(url).is_some() {
                        let title = t["title"].as_str().unwrap_or_default().split(" | ").next().unwrap_or_default().trim().to_string();
                        let info = match prices.get(url).filter(|(at, v)| !v.is_null() || at.elapsed() < Duration::from_secs(600)) {
                            Some((_, v)) => v.clone(),
                            None => {
                                let v = crate::prices::steam_for(&title);
                                prices.insert(url.to_string(), (std::time::Instant::now(), v.clone()));
                                v
                            }
                        };
                        if !info.is_null() {
                            eval(&state, session, &format!("{STEAM_ON_EPIC}({info})"));
                        }
                    }
                    // The "in your library" bar on product pages; the page reloads itself once
                    // after opening, so it's added whenever it isn't there.
                    if kind == "page" && slug_of(url).is_some() {
                        let title = t["title"].as_str().unwrap_or_default();
                        let info = infos.entry(url.to_string()).or_insert_with(|| bar_for(&state, url, title)).clone();
                        if let Some(info) = info {
                            if eval(&state, session, "!!document.getElementById('weener-in-library')") != json!(true) {
                                eval(&state, session, &format!("{BAR}({info})"));
                            }
                        }
                    }
                }
                let _ = state.cdp.call("Target.detachFromTarget", json!({ "sessionId": session }), None);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(slug_of("https://store.epicgames.com/en-US/p/rocket-league"), Some("rocket-league".into()));
        assert_eq!(slug_of("https://store.epicgames.com/p/fortnite--save-the-world?lang=en-US"), Some("fortnite--save-the-world".into()));
        assert_eq!(slug_of("https://store.epicgames.com/en-US/browse?q=x"), None);
        assert_eq!(norm("Rocket League®"), "rocketleague");
    }
}
