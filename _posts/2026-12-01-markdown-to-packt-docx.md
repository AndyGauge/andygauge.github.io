---
layout: post
section-type: post
title: "Writing a Packt Book in Markdown: the docx Tool Behind Rewrite It in Rust"
tags: [ '2026', 'rust', 'writing', 'tooling', 'open-source' ]
---

**TL;DR:** I write *Rewrite It in Rust* in Markdown. My publisher, Packt, works in Word: their own paragraph styles, tracked changes, comment threads. A single Rust binary, [`docx`](https://github.com/AndyGauge/riir-docx), sits between the two. It builds each chapter onto Packt's author template, refuses to build while a snippet lacks its companion-code link or a citation names an unknown source, and numbers the citations and code references. When an edited chapter comes back, it reads the comments and tracked changes out of it, and it writes my answers back in as tracked changes. Everything starts from Markdown, and once an editor has touched a chapter, the docx wins. The code is now public at [github.com/AndyGauge/riir-docx](https://github.com/AndyGauge/riir-docx).

## The problem

A Packt chapter is a `.docx` that uses Packt's styles: `P0 - Paragraph` for body text, `C0 - CodeBlock` for code, `CS - Keyword` for a key term on first use, `HS - Heading 1` for a section, and a few dozen more. The editor reads it in Word, leaves comments, makes tracked changes, and sends it back. I answer in the same file.

I do not write in Word. I write in Markdown, one file per heading, next to the real code each chapter runs, with agents helping me draft, check sources, and review. So the book needs two directions:

1. **Out:** Markdown to a docx that looks like an author typed it into Packt's template by hand.
2. **Back:** a docx full of comments and tracked changes to something I can read, act on, and answer in kind.

The first version was a Python script around `python-docx`. It worked until the book needed things that script was bad at: citations numbered per chapter, tracked changes written in my name, and the ability to tell which `[3]` in a returned file was which source. I replaced it with a Rust crate. It is about 8,500 lines in 13 modules, on top of `quick-xml`, `zip`, `rusqlite`, `clap`, `regex`, and `similar`.

## A chapter on disk

A chapter is a folder:

```
chapter15/
├── 0-preamble.md            introduction, "This chapter covers", Technical Requirements
├── 1-reading-the-accdb.md   one file per heading
├── 2-data-that-doesnt-fit.md
├── ...
├── 7-summary.md             # Summary, # Key Takeaways:, "In the next chapter"
├── fig-15-1-duplicates.png
├── scaffold.md              paragraph-level plan (never built)
└── outputs/                 real console output the prose quotes
```

Each heading file opens with a `# Section Target` block that says what the section has to do and how many words it gets, then `---`, then the prose. The builder drops the target and keeps the budget. That budget matters because a Packt chapter has a page count.

## Out: `docx build`

```
docx build chapter15 "Extraction and Cutover" --number 15
```

The build opens Packt's template, copies every part of it byte for byte, and writes only four: `document.xml`, its relationships, `numbering.xml`, and `[Content_Types].xml`. Page size, margins, fonts, and code shading all come from the template. Nothing in the builder hardcodes geometry, so when Packt changes a style, I swap the template and rebuild.

The Markdown maps onto named styles:

| Markdown | Packt style |
|---|---|
| paragraph | `P0 - Paragraph` |
| ` ```rust ` fence | `C0 - CodeBlock`, one paragraph per line |
| untagged fence | `C0 - ConsoleBlock` |
| `**term**` | `CS - Keyword` |
| `__Save__` | `CS - Screentext` (a button, a menu) |
| `*Chapter 4*` | `CS - Italic` |
| `` `code` `` | `CS - InlineCode` |
| `- item` | `L1 - Bullet` |
| `1. step` | `L1 - Numbered` (Word numbers it) |
| `> quote` | `QS - Quote [PACKT]` |
| `> [!TIP] Title` | Packt tip box |
| `![Figure 15.1: ...](fig.png)` | figure plus caption, natural size up to the column |

A few layout rules come for free. A code block never splits across pages, the sentence introducing it (the one ending in `:`) stays with it, and a list keeps its lead-in.

Before it writes anything, the build checks the chapter and prints a report. Here is the real one from Chapter 15 this morning:

```
1597 paragraphs in 15 chapters. Keywords: 23 problem(s). Citations: 83 marker(s)
to 66 source(s), 0 unknown id(s). Claims without a citation: 79 open, 80 dismissed.
Code references: 74 in 11 chapter(s).
   4  not defined
   1  spelled out again
   1  spelled out, not bold
  13  used before spelled out
   4  wrong long form

8 snippet(s) linked, 0 problem(s)

Fit (prose words against each Section Target's budget):
  0-preamble.md                                      201 /     -  no budget stated
  1-reading-the-accdb.md                             509 /   550
  2-data-that-doesnt-fit.md                          606 /   650
  3-running-old-and-new.md                           567 /   600
  4-double-order-risk.md                             631 /   600  31 over
  5-the-cutover-moment.md                            302 /   400
  6-project-evaluation.md                            297 /   300
  7-summary.md                                       196 /     -  no budget stated
  3309 words and 98 code lines: about 14.7 pages before figures
  every code line fits 70 characters
```

Some of those lines warn, and some refuse. The build will not run while:

- a code fence with a language tag has no companion-code link,
- a code line is wider than 70 characters (a Packt code box holds 70; wider lines wrap in print), or
- a citation names a source the database does not know.

### Code references

Every snippet in the book is real code from the companion repository. In the Markdown, a comment sits directly above the fence:

````
<!-- errata: chapter15/crate/cairn-etl/src/row.rs#L11-L19 -->
```rust
/// A value V1 holds that V2's types will not take.
#[derive(Debug, Clone, PartialEq)]
pub struct Refused {
```
````

The link has to start with the chapter's own folder, so every "see the full code" sends the reader into that chapter's directory and nowhere else. The build prints the path in a right-aligned line under the code box. In the ebook, that line is a link to the file on GitHub at those lines. Snippets are numbered in page order within a chapter, `15a`, `15b`, and so on. Earlier drafts printed QR codes, then short links; both are gone.

### Citations

A claim gets a marker right after its sentence:

```
mdbtools reads `.accdb` on any operating system [@mdbtools].
```

The source lives in the database, added once with `docx source add mdbtools --title ... --url ...`. Numbers restart at `[1]` in every chapter, in order of first citation, and a source cited twice keeps its number. The build prints `[n]`, links it, and writes a `References` heading after the Summary in IEEE style. When an edit moves a number, `docx sync` says so (`Renumbered: Ch. 2 sudo-rs [1] → [2]`) instead of letting it happen silently.

`docx claims` goes the other way. It lists sentences that state a percentage, a multiple, money, a CVE, a large count, a year, or a quotation with no citation behind them:

```
a593e1ff70  Ch. 15 chapter15/1-reading-the-accdb.md ¶7 (count)
        It reads 264,384 rows in 1.5 seconds and refuses 56.
```

That one is the book's own measurement, so I dismiss it with a reason. A dismissal holds until the sentence's text changes.

### Abbreviations

The house rule is that an abbreviation is spelled out once, on its first use in the whole book, as "Long Form (ABBR)", bold, and never again. With 15 chapters written out of order, nobody can keep that in their head. `docx sync` reads every chapter in book order, finds each all-caps token, and checks it against the `keywords` table. The 23 problems in the report above are that check: 13 abbreviations used before the chapter that spells them out.

### Figures

Diagrams come from a `make.py` per chapter that writes SVG and then a 3x PNG. The numbers in the chapter 4 figures are computed with the same formulas as the Rust code they illustrate, so a figure cannot drift from the code. The builder sizes each image from its own pixels and DPI and caps it at the text column.

## Back: when Word wins

Once an editor has worked on a chapter, the returned docx is canonical. Their tracked changes, my replies, and Word-only fixes all live in that file and nowhere else. I never rebuild a returned chapter from Markdown. Everything on the way back works on the docx directly.

### `docx review`

```
docx review B40915_03.docx --all
```

```
# Review: B40915_03.docx

15 comment threads (15 open, 0 resolved). 259 pending tracked changes: [editor] 32, andrewgauger 227.

## Comments

### ¶16 [HS - Heading 1] on "Why"

- **[editor]**: Could we add a short Introduction before the first main section ...
  - ↳ **andrewgauger**: I added an introduction and took your final paragraph here.
```

(The editor's name and words are elided here; the output prints them in full.)

Every comment thread comes out with its replies, whether it is resolved, and the text it is anchored to. After the threads come the pending tracked changes, grouped by paragraph with a little context, and any figure with no caption. `--json` gives the same report to a script or an agent. That turns a returned chapter into a to-do list.

`¶16` is a stable address. `docx text` prints every paragraph as `¶N [style] text` with the same numbering, tracked changes accepted (or rejected, with `--original`):

```
¶1 [HS - ChapterNumber] 15
¶3 [QS - Quote [PACKT]] I'm not switching anybody over until a month-end closes the same in both. To the cent.
¶20 [C0 - CodeBlock] /// A value V1 holds that V2's types will not take.
```

One trap I hit: I made edits in a returned chapter before noticing Track Changes was off. `--baseline chapterN/final.md` diffs the docx against the Markdown it was built from in git. That surfaces edits nobody can see in Word.

### `docx revise`

My answers go back in as tracked changes in my name, so the editor accepts or rejects them like any other. A pass over a chapter is a JSON file of edits, not a one-off script, so it can be read and rerun:

```json
[
  {"op": "replace", "para": "That is Heading 4.", "old": "Heading 4",
   "new": [["Painting the Labels on a Second Canvas", "CS - ChapterReference [PACKT]"]]},
  {"op": "insert", "para": "Nothing jumps.", "text": " Figure 4.5 shows it."},
  {"op": "paragraphs", "after": "Each of those is", "add": [
    {"style": "P0 - Paragraph", "text": "This chapter covers the following:"},
    {"style": "L1 - Bullet", "text": "The palette"}]},
  {"op": "delete", "para": "TL;DR:"},
  {"op": "figure", "after": "One array read.", "image": "fig-5-1.png",
   "caption": "Figure 5.1: The 256-entry palette", "callout": " Figure 5.1 shows all 256."}
]
```

Each edit finds its paragraph by a piece of text that must appear in exactly one paragraph, read with tracked changes accepted. A paragraph number would go stale as soon as an earlier edit inserted something, and a quote of the text does not. Edits apply in order, so a later edit can find a paragraph an earlier one added. Inserted text takes the formatting of the text around it unless a piece names a style. Only `word/document.xml` changes. The rest of the package is copied as is, and the original file is never touched: `--out` is required.

Three more commands do the same for the book's bookkeeping in a returned file:

- `docx cite` adds citation markers as tracked insertions.
- `docx renumber` numbers a docx's citations in their order in the file and writes its References after the Summary.
- `docx code-refs` takes the errata markers from the chapter's Markdown and adds the code-reference line under each matching snippet. In the early chapters, it also took out the QR codes.

### Hidden metadata in bookmarks

A returned docx has no idea that its `[3]` is the mdbtools source. The tool needs to know so it can renumber, so every citation it writes is a tracked insertion of `[n]` inside a Word bookmark named `cite<k>_<source id>`. Code references sit inside `coderef<k>` bookmarks. Bookmarks are invisible in Word, survive editing, and travel with the text when an editor moves a paragraph. They are how `docx sync` reads a hand-edited chapter back into the same database as the Markdown ones.

## `book.db`

The book's state lives in one SQLite file at the repository root, committed. Some tables are kept by hand through the CLI: `keywords`, `sources`, the dismissed claims, and `chapters` (whether each chapter is read from a docx or a Markdown folder). The rest are rebuilt from the chapters by every `docx sync`: every paragraph with its ¶ number, every keyword use, every citation and its number, every unsourced claim.

A SQLite file does not diff well, so sync also writes text views for git: `keywords/registry.md`, `keywords/occurrences.csv`, `citations/registry.md`, and `citations/code-refs.md`. Nobody edits those by hand. A pull request that renumbers a citation shows it as a one-line change in a Markdown table.

## A few implementation notes

- **XML without namespaces.** `xml.rs` is a small owned tree over `quick-xml` that keeps names as written, prefix included (`w:p`, `w15:commentEx`). Every docx part uses the same fixed prefixes, so matching on `w:p` is simpler than resolving namespaces, and it round-trips.
- **A round-trip test.** The test that matters most opens a returned chapter, saves it untouched, and checks that every paragraph reads back the same. If that test fails, every tracked change is suspect. It needs a real returned chapter, so in the public repository it skips.
- **Paragraph addressing is shared.** `review`, `text`, and `sync` count paragraphs the same way: every body paragraph with text on either side of its tracked changes, headings and code included. A ¶ number in one report means the same paragraph in the others.
- **The tool says no.** Most of the value is in the refusals: no build with a missing companion link, an unknown source, or a 71-character code line, and no edit whose anchor text matches two paragraphs. Each one is a mistake that used to reach the editor.

## Using it

The repository is [github.com/AndyGauge/riir-docx](https://github.com/AndyGauge/riir-docx). It is extracted from the book's private repo, and it shows. It expects to live at `scripts/docx` with `book.db` two levels up, the errata checker next to it, and Packt's template at `scripts/packt-template.docx`. The template is not included, because it is Packt's. Read it as a working example of how far a small Rust CLI over `zip` and `quick-xml` can take a Word workflow, not as a library. The style mapping is documented at the top of `src/build.rs`, and the edit format at the top of `src/revise.rs`.

If you write for a publisher that lives in Word and you would rather not, this is the shape that worked for me. Markdown is the source until an editor touches the chapter, the docx is the source after that, and the tool moves changes across that line as tracked changes.
