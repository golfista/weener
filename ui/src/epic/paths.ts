// Folder paths the way the PC writes them: Windows (`D:\SteamLibrary`) or Linux and the Steam Deck
// (`/home/deck/.local/share/Steam`, `/run/media/mmcblk0p1`).

/** A Steam library's folder for Epic games: `<library>\steamapps\epic`, or `<library>/steamapps/epic` on Linux. */
export function epicFolder(library: string): string {
  const lib = String(library || '');
  return lib.startsWith('/') ? lib.replace(/\/+$/, '') + '/steamapps/epic' : lib.replace(/[\\/]+$/, '') + '\\steamapps\\epic';
}
