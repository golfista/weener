// Small controls built from Steam's own parts (settingsParts.ts), shared by weener's settings page and
// its setup guide: in Big Picture a controller reaches only Steam's own focusable components, never a
// plain <button> or <input> (checked in the guide's navigation tree, 2026-12-15).

import { h } from '../h';
import { settingsParts } from './settingsParts';

/**
 * Steam's controller-navigation group (its Panel): the controller moves left/right inside a row
 * group and up/down inside a column group. Without one, Big Picture picks the nearest control on
 * screen, so Down could land on a button to the right (user, 2026-12-09).
 */
export function Group(props: { key?: any; row?: boolean; style?: any; children?: any }) {
  const P = settingsParts().Focusable;
  const style = props.row ? { display: 'flex', alignItems: 'center', gap: 8, ...props.style } : props.style;
  if (P) return h(P, { 'flow-children': props.row ? 'row' : 'column', style, children: props.children });
  return <div style={style}>{props.children}</div>;
}

/** Steam's text input (in Big Picture it brings up Steam's on-screen keyboard). */
export function TextInput(props: { value: string; spellCheck?: boolean; onChange: (v: string) => void; placeholder?: string; password?: boolean; label?: string; description?: string }) {
  const T = settingsParts().TextField;
  if (T) return h(T, { label: props.label, description: props.description, value: props.value, placeholder: props.placeholder, spellCheck: props.spellCheck, type: props.password ? 'password' : 'text', onChange: (e: any) => props.onChange(String((e && e.target && e.target.value) ?? '')) });
  return (
    <input
      className="DialogInput DialogTextInputBase"
      type={props.password ? 'password' : 'text'}
      value={props.value}
      placeholder={props.placeholder}
      spellCheck={props.spellCheck}
      onInput={(e: any) => props.onChange(e.target.value)}
      style={{ width: '100%', height: 36, padding: '0 10px', background: '#32353c', border: 'none', color: '#dcdedf', fontSize: 14 }}
    />
  );
}
