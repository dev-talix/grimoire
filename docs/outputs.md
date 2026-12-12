# Reports, charts and media in chat

When a familiar makes a file, Grimoire shows it under the reply that names it. Click a thumbnail
or chip to view the file without leaving Grimoire. When a reply includes a table of numbers, you
can show that table as a chart.

This works on the Mac app for familiars whose workspace is on this Mac. Familiars on a linked Mac
or reached over SSH, local text-only models and the phone companion don't show outputs.

## Ask for an output

Ask the familiar to save the file in its workspace and to name the path in its reply, for example:

- "Plot weekly signups from `signups.csv` and save it as `charts/signups.png`."
- "Write the findings as a self-contained HTML report in `reports/q3.html`. Put the CSS inline and use SVG or PNG for the charts."
- "Turn this script into speech and save it as `audio/intro.m4a`."
- "Give me the totals as a Markdown table."

Grimoire finds paths in code spans, Markdown links and plain text. A path can be relative to the
workspace or absolute inside it. A reply can show up to 12 files.

## What Grimoire shows

| Kind | Files | Viewer |
| --- | --- | --- |
| Image | `.png` `.jpg` `.jpeg` `.gif` `.webp` `.svg` | A thumbnail in the reply. The viewer shows the full image. |
| Video | `.mp4` `.m4v` `.mov` `.webm` | A player with controls. |
| Audio | `.mp3` `.m4a` `.wav` `.ogg` `.oga` `.flac` | A player with controls. |
| Report | `.html` `.htm` | The page in a sandboxed frame. |
| Markdown | `.md` `.markdown` | Rendered with the chat's Markdown rules. |
| Table | `.csv` `.tsv` | The first 200 rows, plus a chart when the data fits one. |

Show in Finder opens the file's folder. Grimoire never opens an output in another app on its own.

## Charts

Grimoire draws a chart for a Markdown table in a reply or a CSV file when:

- the table has 2 to 60 rows,
- one column holds labels, and
- at least one other column holds only numbers. Grimoire reads `1,234`, `$12.50` and `45%` as
  numbers and leaves blank cells as gaps.

If every column holds numbers, as in a table of years and totals, the first column becomes the
labels. A chart draws up to 4 number columns and says how many it left out. Switch between bars
and a line, hover over a row or step through rows with the arrow keys to read its values, and
click a legend entry to hide that column. The table stays in the reply as the readable version.

## Safety limits

- **Inside the workspace only.** Grimoire resolves links before checking a path. It refuses
  anything outside the familiar's workspace, including files a link points to there.
- **No hidden files.** A path with any part that starts with a dot, such as `.env` or
  `.git/...`, is refused.
- **Listed types only.** Other files, including scripts, never load. Grimoire checks each
  request again when the file loads.
- **Reports can't run code or load from the network on their own.** HTML reports load in a frame with every
  sandbox restriction on. A content security policy blocks scripts, forms, and loads from the
  network. Images, styles, fonts and media load only from the same workspace. A report built on a
  JavaScript chart library shows up blank. Ask for SVG or PNG charts instead.
  A link you click in a report can still open a web page inside the viewer frame. Scripts stay
  off there too.
- **Only Grimoire's chat windows can load outputs.** The `output://` scheme answers only the main,
  dock and quick-ask windows.
- **Size limits.** Images and reports load whole up to 20 MB. Audio and video stream in
  pieces of up to 4 MB, so long recordings play without loading at once. Markdown and CSV files
  over 2 MB don't open in the viewer.

Nothing is uploaded or sent anywhere. Grimoire reads the files where the familiar saved them.
