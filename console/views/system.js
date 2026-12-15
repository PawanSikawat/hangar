// The design system: tokens and every component, in one place.
import {
  view, layout, top, html, head, card, kv, grid, btn, ibtn, input, select, check, toggle, field, alert, empty, pill, chip, tag, ring, stats, tabs,
  pri, own, itemStatus, runPill, closurePill, checkPill, PRIORITIES, OWNERS, ITEM_STATUSES, code, skelRows, row, meta, runRing, steps,
} from "../mock.js";

const sw = (name) => html`<div class="kv"><small class="mono">--${name}</small><b><span style="display:inline-block;width:100%;height:28px;border-radius:6px;border:1px solid var(--line);background:var(--${name})"></span></b></div>`;
const line = (...xs) => html`<div class="pad chipset">${xs}</div>`;

function page() {
  top(["Design system"]);
  layout("canvas").detail(html`
    ${head("Design system", ["components.js", "styles.css", "views.css"], "Faucet's console design system, with Hangar's violet accent. Violet marks only what is selected or primary: the current nav item, the selected row, active tabs and segments, the primary button. Status colours carry meaning and nothing else.")}
    ${card({ title: "Surfaces and text", body: grid(4, ["bg", "panel", "panel-2", "hover", "line-soft", "line", "line-strong", "text", "text-2", "muted", "faint"].map(sw)) })}
    ${card({ title: "Accent and status", body: grid(4, ["accent", "sel-fill", "sel-line", "sel-ink", "ok", "warn", "bad", "info"].map(sw)) })}
    ${card({ title: "Hangar vocabulary", body: html`
      ${line(...PRIORITIES.map(pri))}
      ${line(...OWNERS.map(own))}
      ${line(...ITEM_STATUSES.map(itemStatus))}
      ${line(...["queued", "running", "blocked", "succeeded", "failed", "cancelled"].map(runPill))}
      ${line(closurePill("open"), closurePill("closed_with_open_items"), closurePill("closed"))}
      ${line(checkPill("pass"), checkPill("warn"), checkPill("fail"), checkPill("skip"))}` })}
    ${card({ title: "Rings, pills, chips, tags", body: html`
      ${line(ring(), ring("", "hollow"), ring("info", "half"), ring("ok"), ring("warn"), ring("bad"))}
      ${line(pill("neutral"), pill("ok", "ok"), pill("warn", "warn"), pill("bad", "bad"), pill("info", "info"), pill("pending", "warn"))}
      ${line(chip("#lumen"), chip("Bash(gh pr view *)", "mono"), tag("global"), tag("local"), tag("event"))}` })}
    ${card({ title: "Buttons", body: html`
      ${line(btn("Default"), btn("Primary", { kind: "primary", icon: "play" }), btn("Danger", { kind: "danger", icon: "trash" }), btn("Quiet", { kind: "quiet" }), btn("With key", { icon: "check", kbd: "a" }), btn("Small", { cls: "sm", icon: "copy" }), btn("Disabled", { disabled: true }))}
      ${line(ibtn("plus", { title: "Icon button" }), ibtn("theme", { on: true }), ibtn("bell", { dot: true }))}` })}
    ${card({ title: "Form controls", body: html`<div class="form two">
      ${field("Text", input("hangar", { ph: "placeholder" }), { help: "Help text under a field." })}
      ${field("Required", input("", { ph: "empty" }), { req: true, err: "This field is required." })}
      ${field("Select", select([["me", "Me"], ["claude", "Claude"]], "claude"))}
      ${field("Search", input("", { ph: "Search titles and detail", icon: "search", type: "search" }))}
      <div class="field"><label>Checks</label><div class="chipset">${check("Checked", true)}${check("Unchecked")}${toggle("Toggle on", true)}${toggle("Toggle off")}</div></div>
      <div class="field"><label>Segments</label><span class="seg"><span class="on">open</span><span>in progress</span><span>blocked</span><span>done</span></span></div></div>` })}
    ${card({ title: "Tabs, stats, steps", body: html`<div class="pad stack">${tabs([["Mine", 6], ["Claude", 2], ["Waiting", 1]], "Mine")}${stats([["required", 3, "bad"], ["recommended", 2], ["optional", 1]], 0)}${steps([["Read", "done"], ["Verify", "cur"], ["Draft", ""]])}</div>` })}
    ${card({ title: "List rows", body: html`<div class="rows" style="padding:6px">${row(runRing("running"), "Selected row", "14m", meta(["running", "release-vote", "event"]), { on: true })}${row(runRing("succeeded"), "A row", "2h", meta(["succeeded", "lumen-discuss", "event"]))}${row(runRing("failed"), "A failed row", "5h", meta(["failed", "lumen-discuss"]))}</div>` })}
    ${card({ title: "Alerts", body: html`<div class="pad stack">${alert("Neutral.", "Context for what follows.")}${alert("Done.", "It worked.", "ok")}${alert("Careful.", "Something needs a look.", "warn")}${alert("Failed.", "What went wrong and what to do.", "bad", btn("Retry", { icon: "refresh", cls: "sm" }))}</div>` })}
    <div class="pair">${card({ title: "Empty", body: empty("Nothing here yet.", "What would be here, and how to add it.", { icon: "todo" }) })}${card({ title: "Loading", body: html`<div class="pad">${skelRows(3)}</div>` })}</div>
    ${card({ title: "Code", body: html`<div class="pad">${code("trigger:\n  type: event\n  match: '^\\[VOTE\\]'   # a new thread\n  closes_case: '\\[RESULT\\]'\nexecutor: { type: claude, effort: high, max_budget_usd: 25 }")}</div>` })}
    ${card({ title: "Key-value grid", body: grid(4, [kv("Listens on", "127.0.0.1:7878"), kv("Runs at once", 2), kv("Triage model", "haiku"), kv("Tick", "15 s", "how often triggers are checked")]) })}`);
}

view("system", {
  label: "Design system", icon: "layers", nav: "", shape: "canvas", summary: "Tokens and every component.",
  states: { default: { label: "Tokens and components", tall: true, render: page } },
});
