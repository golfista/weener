# translating weener

weener shows its texts in the language steam is set to (steam → settings → interface → language). every
language is a folder here, named with its language code; english (`en`) is the original. a text a language
doesn't have yet shows in english, so a translation can be done a bit at a time.

## add or fix a language

1. copy the `en` folder and name the copy with the language's code: `fr`, `de`, `pt-BR`, `zh-CN`…
   (steam's portuguese is `pt`, its brazilian portuguese `pt-BR`; spanish and latin american spanish both use `es`).
2. in each file, translate the text on the right of each `:`. leave the names on the left alone.
3. keep everything in `{curly brackets}` exactly as it is (`{name}`, `{count}`): weener puts a name or a number
   there. you can move it inside the sentence.
4. texts ending in `_one` and `_other` are the same sentence for one thing and for several. if your language has
   more forms, add them next to these with the same name: `_zero`, `_two`, `_few`, `_many`
   ([which forms your language uses](https://www.unicode.org/cldr/charts/latest/supplemental/language_plural_rules.html)).
5. check it: `node tools/locales.mjs check fr` lists what's still missing and anything that doesn't match english.
6. send it as a pull request on github, or open an issue with the files attached.

steam's own words (play, install, cancel, downloads…) aren't here: weener uses steam's, so they're already in
your language.

## for weener's code

- every text a person sees comes from here: `t('area.id')` in the ui (`ui/src/i18n.ts`), never a string in the
  code. ids are short and stable (`settings.balance.label`), grouped by the screen or area they're on; one file
  per area (`settings.json`, `freegames.json`…).
- if steam already has the exact text, use steam's: `steamText('#Button_Cancel')`. it is translated into every
  language steam has.
- whole sentences only, with `{placeholders}`: never glue pieces together ("downloading " + n + " of " + m), the
  word order changes between languages. numbers and dates go through `formatNumber` / `formatDate`.
- a number of things: `tn('freegames.claimed', n)` with `claimed_one` / `claimed_other` in the file.
- a new text goes into `en` first; `node tools/locales.mjs check` shows which languages miss it.
- epicd's messages that reach the screen carry a `code` (and its values) next to the english `message`; the ui
  shows `t('errors.<code>')` and falls back to the message.
- to see what isn't translated yet and where a longer language would be cut off, without changing steam's
  language: set `localStorage weener.lang` to `pseudo` in steam's ui and reload weener (`es`, or any folder,
  shows that language).
