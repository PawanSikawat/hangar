import { view } from "../mock.js";
import { docsPage } from "./skills.js";

view("guidelines", {
  label: "Guidelines", icon: "compass", summary: "How an automation must behave; they go into the system prompt.",
  states: {
    index: { label: "Index", covers: ["GET /guidelines"], render: () => docsPage("guideline", "") },
    global: { label: "Global guideline", sel: true, render: () => docsPage("guideline", "public-voice") },
    local: { label: "Local guideline", sel: true, render: () => docsPage("guideline", "review-format") },
    empty: { label: "Empty", render: () => docsPage("guideline", "", { docs: [] }) },
    "tag-filter": { label: "Filtered by #writing", covers: ["tag strip"], render: () => docsPage("guideline", "public-voice", { tags: ["writing"] }) },
    "tag-add": { label: "Adding a tag", sel: true, covers: ["suggestions"], render: () => docsPage("guideline", "public-voice", { tagEdit: "air" }) },
  },
});
