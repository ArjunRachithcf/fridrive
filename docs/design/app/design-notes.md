# The app: design notes

The design of FriDrive's app, chosen 2026-12-25. `prototype.html` beside this file shows it in any browser, without a network; the strip at its top picks a state, the look and the motion. All data in it is made up. `mark/` holds the mark, `app-icon/` the app's icon.

The prototype is the picture to build after, not a second specification. The Agent's data decides what a screen can say: a figure, a preview or a choice the Agent does not give is not built, and what the prototype marks "Later" is left out until it exists. The app is a desktop app; the prototype's layout for a phone shows where the design could go.

## Concept

Every section opens on a stage, a framed scene with its own light, and the thing the section is about stands on it:

- the places as terraces that rise to the chalet, with the herd climbing them;
- a file's versions as a deck of sheets;
- a question as two sheets that pile or part;
- a rule as one sheet wired to the places.

Beside the stage, flat fields carry the app's own voice: what to do, what was done, the open place, the chosen rule. One large sentence or number leads each screen. Lists are plain rows with hairlines, never boxes in boxes.

**Light.** Clear by day, a dark blue night in the dark look, grey when something is wrong.

**The herd** has character, and never loops: it hops, one cow after the other, when it comes home, and the first cow nods once when This week is opened and all is well. Files that no device reaches a copy of are said beside it with a warning mark and in the colour of what is wrong, never as on their way.

## Navigation

Five sections: This week, Files, Questions, Places, Rules. They are names of screens; the terms of `GLOSSARY.md` stay in code, in `fri` and in the protocol.

| | From 720 px | Narrower |
|---|---|---|
| Sections | A floating sidebar, with the count of questions, and the state at its foot | The prototype's phone layout: a floating pill, where only the section one is in carries its name |
| Find and do | A field at the top | A round button beside the pill |

Keys: Ctrl K (Cmd K on a Mac) finds a file or something to do, from everywhere. Alt 1 to 5 go to a section. Ctrl Z undoes what was told last. `/` leads to the search of Files. Escape closes what lies over the window.

Room is kept for what comes: Filings and Merges as lines of what was done this week, duplicates and documents to check as further kinds of question, further clouds as further places, a rule per category as further rows.

## Components

| Component | Notes |
|---|---|
| Stage | Sky, drawn alp (a far range with snow, a near slope with firs, which are left out under Questions, where words stand there), sun or moon, a cloud when something is wrong |
| Terraces | One slab per place, joined by cables. Filled: FriDrive can use it now. Hollow: it cannot, and says why. Dashed: it asks to join. With more than six places they are lower (46 px) and the herd is smaller, so nine fit in about 720 px. What a place says wraps and is never cut |
| Field | A large flat area with one big line and rows under it, in a tone: pale, blue, black (white in the dark look) |
| Panel | A surface that floats on the light, with a fine edge and a shine along its top |
| Page | A file as a sheet: its kind, name, date and size |
| Deck | Sheets in depth, moved through by the line of time |
| Line of time | A track with a mark per version, in three bands, and a round knob |
| Question | The object on the stage, the answers in a bar at its foot. The first press shows what an answer does, the second gives it, and only once it could be read for a second. A press within 400 ms of the one before counts for nothing, so a run of them gives no answer, and a switch that presses about once a second does. If what is asked changes meanwhile, the choice is dropped and the question says so |
| Choice | A column of fields to pick from; the chosen one is blue |
| Buttons | Filled pills without outlines: blue for the one thing to do, black (white in the dark look) for the others, only text for the quiet ones. One that takes no press yet says so to a screen reader, keeps the focus, and does not start its second anew |
| Told bar | A slab at the bottom that says what was done, with Undo where there is one. The page ends above it, and it stands beside the navigation, so that it lies over no words or buttons. One that is done and leaves nothing to do or read goes by itself after 8 seconds in which the window was used and neither the pointer nor the focus was on it; after 20 with a screen reader, and always on Linux, where Flutter does not tell whether there is one |
| Command entry, dialog | Over the window, on a scrim. Removing for good asks for a typed yes; what is typed before its cost could be read for a second is not taken, and a name that changes meanwhile, or a cost that takes more than was read, asks anew |
| Rule | The choices in a panel, with "Your own" as three steppers; beside them a sheet wired to the places that would hold its copies, which the Agent names. A place the rule asks for and there is none of yet is dashed |

A state is always a shape and a word, never colour alone.

## Tokens

Black, white and gentian blue. Radii: mark 5, control 10, slab 14, panel 20, stage 26, field 28.

| Token | Light | Dark | Use |
|---|---|---|---|
| text / muted | #17171a / #5b5b62 | #f2f1ee / #a5a5ad | Words |
| window | #eceef3 | #0c0d11 | The ground, under the light |
| sky / far sky | #c9d8f1 / #e9edf5 | #1a2b50 / #10141f | The light; grey when something is wrong |
| ridge, near ridge, snow | #d6deeb, #c5d0e2, #f6f8fc | #151b2a, #1b2336, #2a3550 | The alp |
| panel, solid | white at 68%, #fbfbfc | white at 6%, #1a1b21 | Surfaces; solid where they hide what is under them |
| accent / on it | #2f5fb0 / #ffffff | #8fb2f0 / #0e1220 | The one thing to do, what is picked, the focus |
| button / on it | #17171a / #ffffff | #f2f1ee / #121214 | Every other button |
| edge | #6c6c75 | #7b7b84 | The boundary of a text field |
| good, warn, bad | #207e5f, #ad5700, #782611 | #15a4c1, #e57300, #e6515d | States |
| slab | #2b2b31 to #17171a | #3a3a43 to #26262d | A place, the told bar |
| field ink / on it | #17171a / #ffffff | #f2f1ee / #121214 | This device; what is wrong |
| field ink 2 / on it | #2c2f3a / #ffffff | #c6c8d0 / #121214 | Your other devices |
| field blue / on it | #2f5fb0 / #ffffff | #2f5fb0 / #ffffff | A place at home; what asks; the chosen rule |
| field pale / on it | #c3d3ef / #17171a | #24365c / #f2f1ee | A place in another location |
| field mist / on it | #dde6f5 / #17171a | #1a2540 / #f2f1ee | What is calm: nothing to do, what was done |

**Type.** Jost for statements, figures and names; Red Hat Text for the rest, at 15 px. Both are under the SIL Open Font License. A statement is Jost 700 at 40 to 60 px, letter spacing -0.038em, line height 0.98; a title 30; the big line of a field 44; figures 28 to 40; a version's date 32; a place's name 17.

**Motion.** Press 90 ms, quick 160, move 300, settle 480, travel 900. What comes in slows down (0.2, 0.8, 0.2, 1); what is picked up goes a little past its end (0.3, 1.3, 0.5, 1); what lands does so with weight (0.34, 1.56, 0.64, 1). The hop takes 620 ms, each cow 90 ms after the one before; the nod 900 ms. With reduced motion nothing travels: everything is at its place at once.

## In Flutter

Nothing needs `BackdropFilter`, a shader or a plugin (ADR 0031).

| Thing | How | Cost |
|---|---|---|
| Light, alp | Gradients and `Path`s in one `CustomPainter` | Painted once per look and weather. A gradient is drawn one unit large and scaled up: over more than some 250 px a graphics card that counts in 16 bits ends it half way, at an edge, which no test in software shows |
| Terraces | Laid out after their text, the cables drawn from the laid-out places | Cheap |
| Hop and nod | One `AnimationController` with an `Interval` per cow | Cheap; plays once |
| Grid of pages | `GridView.builder`, which builds only what shows | Cheap; a sheet is a few rectangles |
| Line of time | Slider semantics over a `CustomPainter` | Cheap |

## What it asks of the Agent

In the protocol (ADR 0026) since the design was chosen: what was done this week, day by day (`activity`), and the free and total room of this Device's own disk. Files without a search, newest first, in pages, are in it too (`files` with `newest`), as is how many are in the Trash. So is which places would hold a file's copies under a rule (`rule_effect` with `stores`). Not in it: undoing what the list of the week says, or a restore named as one; how long the Trash keeps a File, so the app names no days; the room of another Device's disk, which its slab leaves out. Previews of a File's content are not assumed: the prototype's lines and landscapes on its sheets stand in for them.

## Known limits

- The terraces, stages and line of time were checked for contrast, keyboard, longer words and frame rate in a browser only. The app's own tests do so for what is built.
- The app draws the dark look's *bad* as #f06570, a little lighter than here, so that its words keep 4.5 to 1 on every panel.
- Between 720 and 1240 px the hero of This week is a single column and less refined.
- In the dark look the buttons that are not the one thing to do are white, and heavier than in the light look.
- Not looked at in the prototype: scaled text, the system's high contrast, right to left.

## The mark

A stack of drives with a chalet on top. Three drawings by size: `mark` from about 200 px, `middle` from about 48, `small` below. Each has an `-on-dark` twin; `with-name` sets the name beside it. The app's icon is the black drawing on white, in the same three sizes: `app-icon-white-small` makes the 16 and 32 px pictures, `-middle` 64 to 256, `app-icon-white` 512 and 1024, each with the clear margin a Mac expects (832 of 1024).
