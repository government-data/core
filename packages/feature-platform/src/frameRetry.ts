/**
 * A frame whose page did not load (2026-12-26): the browser shows its own
 * error page in it — another origin, so the shell cannot read it — when a
 * load failed on the way (the network changed, a connection reset). Left
 * so, the app stays blank until the person reloads the whole page. A frame
 * of a page on this site that ends on such a page is loaded again a few
 * times, waiting longer each time; one that loads its page is counted from
 * zero again.
 */

/** How long to wait before each new try, in milliseconds. */
export const RETRY_DELAYS = [1000, 3000, 8000] as const;

/** The wait before try `tries + 1`; `undefined` once they are spent. */
export function retryDelay(tries: number): number | undefined {
  return RETRY_DELAYS[tries];
}

/**
 * Whether a frame whose page cannot be read ended on the browser's error
 * page: its app's entry is on this site (the shell's origin), so a page
 * of another origin there is not the app's.
 */
export function endedOnError(entry: string, shellOrigin: string): boolean {
  if (entry.startsWith("/")) return true;
  try {
    return new URL(entry).origin === shellOrigin;
  } catch {
    return false;
  }
}

/** The tries spent on a frame's current load. */
const tries = new WeakMap<HTMLIFrameElement, number>();

/** A frame that loaded its page: its tries start from zero. */
export function frameLoaded(frame: HTMLIFrameElement): void {
  tries.delete(frame);
}

/**
 * A frame that ended on the browser's error page: its address is loaded
 * again after the next delay; `false` once the tries are spent.
 */
export function retryFrame(frame: HTMLIFrameElement): boolean {
  const n = tries.get(frame) ?? 0;
  const wait = retryDelay(n);
  const src = frame.getAttribute("src");
  if (wait === undefined || !src) return false;
  tries.set(frame, n + 1);
  setTimeout(() => {
    if (frame.isConnected) frame.src = src;
  }, wait);
  return true;
}
