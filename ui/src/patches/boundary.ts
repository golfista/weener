// An error boundary for patches whose result Steam renders: if Steam's component throws with
// weener's props, the boundary shows Steam's original element instead and turns the patch off.

import { disablePatch } from '../steam/jsxhook';
import { steamReact } from '../steam/modules';

let Boundary: any = null;

/** `fallback` renders Steam's untouched element. */
export function withBoundary(create: (t: any, p: any, k?: any) => any, patchId: string, child: any, fallback: () => any, key?: any) {
  if (!Boundary) {
    const React = steamReact();
    Boundary = class extends React.Component<any, { failed: boolean }> {
      state = { failed: false };
      static getDerivedStateFromError() {
        return { failed: true };
      }
      componentDidCatch(err: unknown) {
        disablePatch(this.props.patchId, err);
      }
      render() {
        return this.state.failed ? this.props.fallback() : this.props.children;
      }
    };
  }
  return create(Boundary, { patchId, fallback, children: child }, key);
}
