// What each choice of an Inbox "need" question does (#28, #46), for every page that shows one: the Inbox's
// detail and the Today page's Now (#49). One set, so a need is answered the same way wherever it is
// asked: there is no second path to decide anything. `after` redraws the page once something changed.

import { api, post } from "./api.js";
import { toast } from "./page.js";
import { fixProblem } from "./fix.js";

/** The handlers for need `n`: `{ choiceId: async () => … }`, resolving `false` when nothing was decided. */
export function needHandlers(n, after = async () => {}) {
  // Releasing a hold is not here: the owner decides that on the run, after looking.
  const go = () => { location.hash = n.href; };
  const again = async (what, ok, bad, path) => {
    try { await post(path); toast(ok, what); } catch (e) { toast(bad(e), "bad"); }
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
    recheck: () => again("ok", "Checked again", (e) => e.message, n.subject === "app" ? "/health" : `/automations/${n.subject}/health`),
    reverify: () => again("info", "Checking… this takes a minute or two", (e) => e.message, `/agents/${n.subject}/verify`),
    test: () => again("ok", "The test got through", (e) => `Test failed: ${e.message}`, `/alerts/channels/${n.subject}/test`),
  };
}
