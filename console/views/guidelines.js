import { view } from "../mock.js";
import { docsPage } from "./skills.js";

view("guidelines", {
  label: "Guidelines", icon: "compass", summary: "How an automation must behave; they go into the system prompt.",
  states: {
    index: { label: "Index", covers: ["GET /guidelines"], render: () => docsPage("guideline", "") },
    global: { label: "Global guideline", sel: true, render: () => docsPage("guideline", "public-voice") },
    local: { label: "Local guideline", sel: true, render: () => docsPage("guideline", "vote-format") },
    empty: { label: "Empty", render: () => docsPage("guideline", "", { docs: [] }) },
  },
});
