// What each choice of an Inbox "need" question does (#28, #46), for every page that shows one: the Inbox's
// detail and the Today page's Now (#49). One set, so a need is answered the same way wherever it is
// asked: there is no second path to decide anything. `after` redraws the page once something changed.
// An answer names the row's `seen` (#62): the server answers only the row as it was drawn.

import { api, post } from "./api.js";
import { toast } from "./page.js";
import { fixProblem } from "./fix.js";

/** The handlers for need `n`: `{ choiceId: async () => … }`, resolving `false` when nothing was decided. */
export function needHandlers(n, after = async () => {}) {
  // Releasing a hold is not here: the owner decides that on the run, after looking.
  const go = () => { location.hash = n.href; };
  const again = async (what, ok, bad, choice) => {
    try { await post(`/needs/${encodeURIComponent(n.key)}/answer`, { choice }, n.seen); toast(ok, what); } catch (e) { toast(bad(e), "bad"); }
    await after();
  };
  return {
    open: go,
    review: go,
    fix: async () => {
      const view = (await api("/definitions/problems")).find((x) => x.key === n.subject);
      if (!view) { toast("This problem is gone or changed; the list will update.", "info"); await after(); return false; }
      if (!view.fixable) { location.hash = n.href; return undefined; }
      await fixProblem(view, after);
      return undefined;
    },
    recheck: () => again("ok", "Checked again", (e) => e.message, "recheck"),
    reverify: () => again("info", "Checking… this takes a minute or two", (e) => e.message, "reverify"),
    test: () => again("ok", "The test got through", (e) => `Test failed: ${e.message}`, "test"),
  };
}
