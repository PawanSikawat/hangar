// The pause-everything switch (Settings, the banner, the palette): a failed request is said out loud
// and never leaves the screen showing a state the server does not have (A07-F007).

/** Pause or resume every trigger. Resolves to whether it took effect; on failure it toasts the error. */
export async function setPausedAll(paused, { post, toast, refreshBadges, pausedText = "Paused" }) {
  try {
    await post("/pause", { paused });
  } catch (e) {
    toast(`Couldn’t ${paused ? "pause" : "resume"} everything: ${e.message}. Nothing was changed.`, "bad");
    return false;
  }
  toast(paused ? pausedText : "Resumed", paused ? "warn" : "ok");
  await refreshBadges();
  return true;
}
