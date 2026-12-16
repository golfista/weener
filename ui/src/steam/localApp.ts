/**
 * An app overview of this PC. Steam also lists another PC's non-Steam shortcuts on the same Steam
 * account (offered as "Stream from <PC>"): those have per-client data for the other PC only and no
 * local entry (second PC, 2026-12-15).
 */
export function isLocalApp(o: any): boolean {
  if (!o) return false;
  if (o.local_per_client_data) return true;
  const clients: any[] = o.per_client_data || [];
  return !clients.length || clients.some((c) => String(c && c.clientid) === '0');
}
