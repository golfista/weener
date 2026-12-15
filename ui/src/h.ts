// JSX factory for weener's own components: always Steam's React instance, so hooks and
// context work inside Steam's tree.
import { steamReact } from './steam/modules';

export const Fragment = Symbol.for('react.fragment');

export function h(type: any, props: any, ...children: any[]) {
  return steamReact().createElement(type, props, ...children);
}

export function useState<T>(initial: T | (() => T)): [T, (v: T | ((p: T) => T)) => void] {
  return steamReact().useState(initial);
}

export function useEffect(fn: () => void | (() => void), deps?: any[]) {
  return steamReact().useEffect(fn, deps);
}

export function useContext<T>(c: any): T {
  return steamReact().useContext(c);
}

export function useRef<T>(initial: T): { current: T } {
  return steamReact().useRef(initial);
}
