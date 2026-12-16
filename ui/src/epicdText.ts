// epicd's English messages that reach the screen, in Steam's language (epicd/src/msg.rs, locales/README.md).
// epicd sends its English text with a stable `code` and the `params` for that text's {placeholders};
// the translated text is locales/<lang>/errors.json under that code, and epicd's English when there isn't one.
//
//   call() rejections          already done in ipc.ts (the Error's message is translated; `.english` and `.code` keep the original)
//   events { message, code, params }, status objects { error, code, params }   epicdMessage(payload)
//   downloads.state jobs { error, errorId, errorParams }                       epicdMessage(job)
//   anything else              epicdText(code, params, english)
import { t } from './i18n';

type Vars = Record<string, string | number>;

/** The text for `code` in the current language, or `english` (epicd's own text) when there is no code or no such text. */
export function epicdText(code: unknown, params: unknown, english: string): string {
  if (typeof code !== 'string' || !code) return english;
  const key = `errors.${code}`;
  const text = t(key as any, params && typeof params === 'object' ? (params as Vars) : undefined);
  return text && text !== key ? text : english;
}

/** The message of an epicd event, status or job object: its `message` (or `error`) translated by its code
 *  (`code` / `params`, or a job's `errorId` / `errorParams`). `key` names the text field when it isn't one of those two. */
export function epicdMessage(o: any, key?: string): string {
  if (!o || typeof o !== 'object') return typeof o === 'string' ? o : '';
  const field = key || (typeof o.message === 'string' ? 'message' : 'error');
  const english = typeof o[field] === 'string' ? o[field] : '';
  return epicdText(o.code ?? o.errorId, o.params ?? o.errorParams, english);
}
