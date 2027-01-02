# Artifacts

The documents, pages and images the agent produces. To edit them: [Studio](studio.md). [All the pages about the interface](../web.md).

When the agent produces a self-contained deliverable (a report in Markdown, an HTML page, an SVG image, a code file), it writes it with the `artifact` tool instead of drowning it in the answer. A card appears in the thread and the artifact opens in a panel on the right: *Preview* or *Code*, list of versions (the last 50 are kept), copy, download, *Edit* (your text becomes a new version, signed "you"), rename and delete. A document that holds tables, and a CSV file, also download as an Excel workbook (menu *⋯*), one sheet per table: it is made by the browser, without a model; numbers and ISO dates (`2027-01-31`) are real numbers and dates, and nothing is turned into a formula. For your company's colours and font, the administrator puts a workbook at `templates/excel.xlsx` in the data folder: the headings take its first accent colour and the cells its body font; its sheets, formats and logo are not taken. A Markdown document also downloads as a Word file (headings, lists, tables, code, bold, italic; a link keeps its address in brackets, and an image its text only), also made by the browser. To use your company's styles (fonts, headings, colours), the administrator puts a Word file at `templates/word.docx` in the data folder; its headers, footers and logo are not taken. It downloads as a PowerPoint presentation too: each heading of the first or second level, or a horizontal rule, starts a slide, lists become bullets, a table has a slide of its own, and a long part goes on over several slides; bold, italic and links are left as plain text. For your company's colours and fonts, the administrator puts a presentation at `templates/powerpoint.pptx` in the data folder; its slide layouts, backgrounds and logo are not taken. *Print or save as PDF*, in the same menu, prints the document alone, black on white: choose *Save as PDF* in the print window of your browser.

An HTML page runs in an isolated frame: it reaches neither the application nor your token, and its network access is cut off.

![Chat: the artifact produced by the agent opens in a panel on the right](../assets/screenshots/web/chat-artifact-en.png)

The **Artifacts** page lists them all: search, filter by type, folder and project, link to the original conversation. An artifact survives the deletion of its conversation. In `enterprise` mode with isolation, each person only sees their own.

![Artifacts: the agent's deliverables in a table, and an HTML page open in its isolated frame](../assets/screenshots/web/artifacts-en.png)

- **Folders and projects**: an artifact can go in a folder (yours, 200 at most) and be attached to a project. One created in a project's folder is attached to it automatically.
- **Several at once**: **Select**, or a **long press** on a line (phone), then *Move…* or *Delete*.
- **Info** (menu "…"): type, size, versions, dates, author, folder, project.
- **Generated images and videos** are artifacts too: the artifact points to the file in the workspace, it does not copy it.

![Artifacts: filed in folders and attached to projects](../assets/screenshots/web/artifacts-folders-en.png)

![Artifacts: a generated video, played in its player](../assets/screenshots/web/artifacts-video-en.png)

![Artifacts: an artifact's Info panel](../assets/screenshots/web/artifacts-info-en.png)

![Artifacts on a phone: a long press selects, the bar at the bottom moves or deletes](../assets/screenshots/web/artifacts-select-mobile-en.png)

## Living artifacts: figures that stay up to date

Ask for a dashboard "that stays up to date": the agent makes an HTML page and tells neo where its figures come from. Each time you open the page, neo asks those sources again and the page redraws itself. No model is called: it costs nothing.

![Artifacts: a living page, whose figures neo keeps up to date](../assets/screenshots/web/artifacts-live-en.png)

- **The sources**, 6 at most: a public `https` address, one of the agent's [HTTP tools](../config/mcp.md#http_tools--a-profiles-http-tools-profileconfigyaml) that reads (`GET`), or a script of the `cron-scripts` folder if your server allows them. A card shows them all, and nothing starts before you accept. A script changed since then no longer runs: ask the agent again.
- **When**: only while someone looks at the page, every 15 minutes unless you ask otherwise (1 minute to 24 hours). **Refresh** asks right away.
- **If a source fails**, the page keeps its last figures; the "i" says which one, and why.
- **To stop**: the cross of the bar. The page stays, with the figures written in it.

The page itself still has no network access: neo hands it the figures.
