// Redraws a patched Steam element when epicd's job states change (install, uninstall…), so
// Steam's views show "Uninstalling", "Downloading"… the moment a job starts or ends.

import { useEffect, useState } from '../h';
import { onJobsChanged } from '../epic/state';
import { onLaunchChanged } from '../epic/launching';
import { onOwnershipChanged } from '../epic/ownership';
import { onCloudChanged } from '../epic/cloud';
import { onDevicesChanged } from '../epic/lan';

/** `render` builds Steam's element for the current state; called on every redraw. */
export function JobAware(props: { render: () => any }) {
  const [, bump] = useState(0);
  useEffect(() => onJobsChanged(() => bump((n: number) => n + 1)), []);
  // ...and when an Epic launch changes step (Launching / Stopping).
  useEffect(() => onLaunchChanged(() => bump((n: number) => n + 1)), []);
  // ...and when the active Epic account changes (Switch / Purchase / Play).
  useEffect(() => onOwnershipChanged(() => bump((n: number) => n + 1)), []);
  // ...and when a game's saves fail or recover (Steam's "Cloud Error").
  useEffect(() => onCloudChanged(() => bump((n: number) => n + 1)), []);
  // ...and when the user's other PCs or their copies change ("Install on <device>", lan.ts).
  useEffect(() => onDevicesChanged(() => bump((n: number) => n + 1)), []);
  return props.render();
}
