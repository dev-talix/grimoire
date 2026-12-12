import { expect, test } from "bun:test";
import { niceTicks, outputPaths, outputUrl, parseDelimited, parseNumber, replyCharts, tableChart } from "./outputs";

const WS = "/Users/me/work/site";

test("finds workspace files a reply names, in code, links and plain text", () => {
  const reply = [
    "I saved the report to `report.html` and the chart to ./out/sales.png.",
    "See [the summary](notes/summary.md) and the clip at /Users/me/work/site/media/demo.mp4.",
    "Data: `out/data.csv`, audio file:///Users/me/work/site/voice%20memo.m4a, and `report.html` again.",
  ].join("\n");
  expect(outputPaths(reply, WS)).toEqual(["report.html", "out/data.csv", "notes/summary.md", "out/sales.png", "media/demo.mp4", "voice memo.m4a"]);
});

test("ignores web links, other folders, hidden tricks and unsupported files", () => {
  const reply = [
    "https://example.com/chart.png and data:image/png;base64,xx.png",
    "/etc/secret.png, ~/Desktop/photo.jpg, /Users/me/work/site-other/a.png",
    "`script.js`, notes.txt, `rm -rf /`, javascript:alert(1).html",
  ].join("\n");
  expect(outputPaths(reply, WS)).toEqual([]);
  expect(outputPaths("plain words only", WS)).toEqual([]);
});

test("caps how many paths a reply can ask about", () => {
  const reply = Array.from({ length: 40 }, (_, i) => `img${i}.png`).join(" ");
  expect(outputPaths(reply, WS)).toHaveLength(24);
});

test("builds output URLs the backend can split back into familiar and path", () => {
  expect(outputUrl("output://localhost", "agent 1", "out/My Chart#1.png")).toBe("output://localhost/agent%201/out/My%20Chart%231.png");
  expect(outputUrl("http://output.localhost/", "a", "r.html")).toBe("http://output.localhost/a/r.html");
});

test("reads numbers the way tables write them", () => {
  expect(parseNumber("1,234")).toBe(1234);
  expect(parseNumber("$12.50")).toBe(12.5);
  expect(parseNumber("45%")).toBe(45);
  expect(parseNumber(" -3 ")).toBe(-3);
  expect(parseNumber("")).toBeNull();
  expect(parseNumber("-")).toBeNull();
  expect(parseNumber("1,2")).toBeNaN();
  expect(parseNumber("Q1")).toBeNaN();
});

test("charts tables that have a label column and number columns", () => {
  const chart = tableChart(["Month", "Revenue", "Note", "Cost"], [["Jan", "1,000", "ok", "400"], ["Feb", "1,500", "", "-"]]);
  expect(chart).toEqual({
    labelName: "Month",
    labels: ["Jan", "Feb"],
    series: [
      { name: "Revenue", values: [1000, 1500] },
      { name: "Cost", values: [400, null] },
    ],
    omitted: 0,
  });
  expect(tableChart(["Year", "Total"], [["2024", "5"], ["2025", "8"]])?.labels).toEqual(["2024", "2025"]);
  expect(tableChart(["Name", "Role"], [["Ada", "Lead"], ["Lin", "Dev"]])).toBeNull();
  expect(tableChart(["Name", "Score"], [["Ada", "3"]])).toBeNull();
  const wide = tableChart(["k", "a", "b", "c", "d", "e", "f"], [["x", "1", "1", "1", "1", "1", "1"], ["y", "2", "2", "2", "2", "2", "2"]]);
  expect(wide?.series.map((s) => s.name)).toEqual(["a", "b", "c", "d"]);
  expect(wide?.omitted).toBe(2);
});

test("finds chartable tables in a reply, including inside lists", () => {
  const reply = "Here you go:\n\n| Team | Wins |\n| --- | --- |\n| Red | 4 |\n| Blue | 7 |\n\n| Who | What |\n|---|---|\n| a | b |\n| c | d |\n\n- Also:\n\n  | k | v |\n  |---|---|\n  | x | 1 |\n  | y | 2 |\n";
  const charts = replyCharts(reply);
  expect(charts.map((c) => c.series[0].name)).toEqual(["Wins", "v"]);
  expect(replyCharts("no tables here")).toEqual([]);
});

test("parses CSV with quotes, blank lines and a row limit", () => {
  expect(parseDelimited('name,note\r\n"Smith, Ann","said ""hi"""\n\nBo,x')).toEqual([
    ["name", "note"],
    ["Smith, Ann", 'said "hi"'],
    ["Bo", "x"],
  ]);
  expect(parseDelimited("a\tb\n1\t2\n", "\t")).toEqual([["a", "b"], ["1", "2"]]);
  expect(parseDelimited("a\n1\n2\n3", ",", 2)).toEqual([["a"], ["1"]]);
});

test("picks round axis ticks that include zero", () => {
  expect(niceTicks(0, 1500)).toEqual([0, 500, 1000, 1500]);
  expect(niceTicks(-3, 7)).toEqual([-5, 0, 5, 10]);
  expect(niceTicks(0, 0)).toEqual([0, 1]);
  expect(niceTicks(12, 97)[0]).toBe(0);
});
