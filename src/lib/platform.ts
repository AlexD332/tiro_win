/** Whether `userAgent` is Android's WebView, as on the phone, rather than the desktop's WebKitGTK. */
export function isAndroid(userAgent: string): boolean {
  return /\bAndroid\b/.test(userAgent);
}

/**
 * Tiro runs on the phone (Android): it records in-person Meetings as one Room Track, and keeps the phone layout
 * even when turned sideways.
 */
export const onPhone = typeof navigator !== "undefined" && isAndroid(navigator.userAgent);

/** Whether `userAgent` is WebView2's, as in the Windows desktop app. */
export function isWindows(userAgent: string): boolean {
  return /\bWindows\b/.test(userAgent);
}

export const onWindows = typeof navigator !== "undefined" && isWindows(navigator.userAgent);
