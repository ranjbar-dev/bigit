import { describe, expect, it } from "vitest";
import {
  applySgr,
  colour256,
  parseLine,
  plainText,
  styleClass,
  styleParts,
} from "./ansi";
import {
  enclosingSections,
  LogModel,
  sectionDuration,
  visibleLines,
} from "./log";

const ESC = "\x1b";
const line = (raw: string, style = 0) => parseLine(raw, style).line;

describe("SGR", () => {
  it("combines colours and attributes and resets", () => {
    const parsed = line(
      ESC + "[1;31mred bold" + ESC + "[0m plain " + ESC + "[4;3;42mu",
    );
    expect(parsed.text).toBe("red bold plain u");
    expect(parsed.segments.map((s) => s.text)).toEqual([
      "red bold",
      " plain ",
      "u",
    ]);
    expect(styleParts(parsed.segments[0].style)).toMatchObject({
      fg: 1,
      bold: true,
    });
    expect(parsed.segments[1].style).toBe(0);
    expect(styleParts(parsed.segments[2].style)).toMatchObject({
      bg: 2,
      underline: true,
      italic: true,
      fg: -1,
    });
    expect(styleClass(parsed.segments[0].style)).toBe("term-fg-1 term-bold");
  });

  it("handles bright colours, defaults and attribute resets", () => {
    let style = applySgr(0, "92;103;1");
    expect(styleParts(style)).toMatchObject({ fg: 10, bg: 11, bold: true });
    style = applySgr(style, "39;49;22");
    expect(style).toBe(0);
    // An empty parameter list and `0;` both reset.
    expect(applySgr(applySgr(0, "31"), "")).toBe(0);
    expect(applySgr(applySgr(0, "31"), "0;")).toBe(0);
  });

  it("maps 256 colours and truecolour to the palette", () => {
    expect(colour256(9)).toBe(9);
    expect(colour256(196)).toBe(9); // bright red
    expect(colour256(21)).toBe(4); // blue
    expect(colour256(232)).toBe(0); // near black
    expect(colour256(255)).toBe(7); // near white
    expect(styleParts(applySgr(0, "38;5;46")).fg).toBe(10);
    expect(styleParts(applySgr(0, "38;2;250;10;10")).fg).toBe(9);
    expect(styleParts(applySgr(0, "48;2;0;0;0")).bg).toBe(0);
    expect(styleParts(applySgr(0, "38:2::0:205:205")).fg).toBe(6);
    // Out-of-range or truncated extended colours are ignored.
    expect(applySgr(0, "38;5;999")).toBe(0);
    expect(applySgr(0, "38;2;1")).toBe(0);
    expect(applySgr(0, "38;7;1")).toBe(0);
  });

  it("carries the style across lines", () => {
    const first = parseLine(ESC + "[32mgreen", 0);
    const second = parseLine("still green", first.style);
    expect(styleParts(second.line.segments[0].style).fg).toBe(2);
  });
});

describe("escapes and control characters", () => {
  it("strips cursor movement, OSC hyperlinks and other controls", () => {
    expect(
      line(
        ESC +
          "[2J" +
          ESC +
          "[1;1Hstart" +
          ESC +
          "]8;;https://x.test" +
          "\x07link" +
          ESC +
          "]8;;" +
          ESC +
          "\\" +
          "\x07\x08 end" +
          ESC +
          "(B" +
          ESC +
          "=",
      ).text,
    ).toBe("startlink end");
  });

  it("drops an incomplete escape at the end of a line", () => {
    expect(line("text" + ESC + "[31").text).toBe("text");
    expect(line("text" + ESC).text).toBe("text");
    expect(line("text" + ESC + "]8;;unterminated").text).toBe("text");
  });

  it("keeps tabs", () => {
    expect(line("a\tb").text).toBe("a\tb");
  });

  it("renders HTML-looking content as inert text", () => {
    const parsed = line(
      '<img src=x onerror="alert(1)"><script>x</script>&amp;',
    );
    expect(parsed.text).toBe(
      '<img src=x onerror="alert(1)"><script>x</script>&amp;',
    );
    expect(parsed.segments).toHaveLength(1);
  });
});

describe("carriage returns", () => {
  it("keeps the text after the last carriage return", () => {
    expect(
      line("Downloading 10%\rDownloading 55%\rDownloading 100%").text,
    ).toBe("Downloading 100%");
  });

  it("treats CRLF as a line ending", () => {
    expect(line("windows line\r").text).toBe("windows line");
  });

  it("keeps earlier text when the overwrite is empty, and clears it on erase", () => {
    expect(line("kept\r").text).toBe("kept");
    expect(line("progress\r" + ESC + "[K").text).toBe("");
  });

  it("applies styles from overwritten parts", () => {
    const parsed = line(ESC + "[33mold\rnew");
    expect(parsed.text).toBe("new");
    expect(styleParts(parsed.segments[0].style).fg).toBe(3);
  });
});

describe("section markers", () => {
  it("parses start and end markers with options", () => {
    const start = line(
      ESC +
        "[0Ksection_start:1700000000:prepare_script[collapsed=true]\r" +
        ESC +
        "[0K" +
        ESC +
        "[36;1mPreparing" +
        ESC +
        "[0;m",
    );
    expect(start.text).toBe("Preparing");
    expect(start.markers).toEqual([
      {
        kind: "start",
        name: "prepare_script",
        time: 1700000000,
        collapsed: true,
      },
    ]);
    const end = line(
      ESC + "[0Ksection_end:1700000012:prepare_script\r" + ESC + "[0K",
    );
    expect(end.text).toBe("");
    expect(end.markers[0]).toMatchObject({
      kind: "end",
      name: "prepare_script",
    });
  });

  it("reads an end and a start on one line", () => {
    const parsed = line(
      "section_end:5:a\r" + ESC + "[0Ksection_start:5:b\r" + ESC + "[0KStep b",
    );
    expect(parsed.markers.map((m) => m.kind + ":" + m.name)).toEqual([
      "end:a",
      "start:b",
    ]);
    expect(parsed.text).toBe("Step b");
  });

  it("does not treat malformed markers as sections", () => {
    expect(line("section_start:abc:name").markers).toEqual([]);
    expect(line("section_start:1:bad name").markers).toEqual([]);
  });
});

describe("LogModel", () => {
  const log = (chunks: string[]) => {
    const model = new LogModel();
    chunks.forEach((chunk) => {
      model.append(chunk);
    });
    return model;
  };

  it("joins escapes and characters split across slices", () => {
    const model = log(["plain " + ESC + "[3", "1mred" + ESC, "[0m end\nnext"]);
    expect(model.lines).toHaveLength(1);
    expect(model.lines[0].text).toBe("plain red end");
    expect(styleParts(model.lines[0].segments[1].style).fg).toBe(1);
    // The unterminated line is shown provisionally.
    expect(model.all.map((l) => l.text)).toEqual(["plain red end", "next"]);
    model.append(" line\n");
    expect(model.all.map((l) => l.text)).toEqual([
      "plain red end",
      "next line",
    ]);
  });

  it("re-renders a progress line as more arrives", () => {
    const model = log(["50%"]);
    expect(model.all[0].text).toBe("50%");
    model.append("\r100%");
    expect(model.all[0].text).toBe("100%");
    model.finish();
    expect(model.lines[0].text).toBe("100%");
  });

  it("builds nested, collapsible sections with durations", () => {
    const model = log([
      "before\n",
      "section_start:10:outer\r" + ESC + "[0KOuter\n",
      "one\n",
      "section_start:11:inner[collapsed=true]\r" + ESC + "[0KInner\n",
      "two\n",
      "section_end:15:inner\r" + ESC + "[0K\n",
      "three\n",
      "section_end:20:outer\r" + ESC + "[0K\n",
      "after\n",
    ]);
    expect(
      model.sections.map((s) => [s.name, s.parent, sectionDuration(s)]),
    ).toEqual([
      ["outer", undefined, 10],
      ["inner", 0, 4],
    ]);
    const texts = (rows: number[]) => rows.map((i) => model.lines[i].text);
    // The inner section starts collapsed; end-only lines are hidden.
    expect(texts(visibleLines(model.lines, model.sections, new Map()))).toEqual(
      ["before", "Outer", "one", "Inner", "three", "after"],
    );
    expect(
      texts(visibleLines(model.lines, model.sections, new Map([[1, false]]))),
    ).toEqual(["before", "Outer", "one", "Inner", "two", "three", "after"]);
    expect(
      texts(
        visibleLines(
          model.lines,
          model.sections,
          new Map([
            [0, true],
            [1, false],
          ]),
        ),
      ),
    ).toEqual(["before", "Outer", "after"]);
    const two = model.lines.findIndex((l) => l.text === "two");
    expect(enclosingSections(model.lines, model.sections, two)).toEqual([1, 0]);
    expect(model.lines[two].number).toBe(two + 1);
  });

  it("closes sections left open by an unmatched end and ignores unknown ends", () => {
    const model = log([
      "section_start:1:a\r\n",
      "section_start:2:b\r\n",
      "section_end:9:a\r\n",
      "section_end:9:zzz\r\n",
      "outside\n",
    ]);
    expect(model.sections.map((s) => s.finish)).toEqual([9, 9]);
    expect(model.lines.at(-1)?.section).toBeUndefined();
  });

  it("parses a 5 MB log quickly and renders only a window of it", () => {
    const row =
      ESC +
      "[32m[INFO]" +
      ESC +
      "[0m compiling crate number " +
      "x".repeat(20) +
      "\n";
    const chunk = row.repeat(Math.ceil((1024 * 1024) / row.length));
    const model = new LogModel();
    const started = performance.now();
    for (let i = 0; i < 5; i++) model.append(chunk);
    const rows = visibleLines(model.lines, model.sections, new Map());
    const elapsed = performance.now() - started;
    expect(model.lines.length).toBeGreaterThan(60000);
    expect(rows).toHaveLength(model.lines.length);
    expect(elapsed).toBeLessThan(3000);
  });
});

it("plainText strips everything but the visible text", () => {
  expect(
    plainText(
      ESC + "[31mred" + ESC + "[0m\nsection_start:1:x\r" + ESC + "[0KHead",
    ),
  ).toBe("red\nHead");
});
