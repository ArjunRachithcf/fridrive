# The app floats on drawn light, and carries its own fonts

Status: Accepted, 2026-12-25 (#378), with the first slice of the redesign (#377). Replaces point 4 of ADR 0030, but for what it says of high contrast and of the Mac's settings.

## Context

The app has a new design (`docs/design/app/`): black, white and gentian blue, a floating sidebar and panels on the light of a sky. The old look laid glass over a picture; its blur was drawn small, once a theme, because Flutter's `BackdropFilter` blurs again at every frame.

## Decision

1. **There is no glass.** The light behind the window is a few gradients in one painter, and surfaces are see-through colours with an edge and a shadow. Nothing is blurred behind a surface, so nothing has to be drawn ahead and kept. No `BackdropFilter`, shader or package comes in its place.

2. **What stands over something else is opaque.** A dialog, the command entry and the told bar are solid, so what is under them never shows through their words.

3. **High contrast has no light.** Where the system asks for high contrast or less transparency, the window is one plain colour, and surfaces are opaque with a strong edge. The Runner still tells the app the Mac's settings, as in ADR 0030.

4. **The fonts are the app's own on every system.** Jost for statements, figures and names, Red Hat Text for the rest, each as one variable font with its SIL OFL licence in `app/fonts/`. The Mac's system font is no longer preferred: words then have the same width on both systems, and the widget tests measure what is shown.

5. **The five sections are names of screens.** This week, Files, Questions, Places and Rules stand in the app only. Code, `fri` and the protocol keep the terms of `GLOSSARY.md`: Places shows Devices and Stores, Questions shows the Review queue.

## Consequences

- The light changes with what the app knows: grey while there is trouble. This is a repaint of the gradients, not a new picture.
- A sign the fonts lack (an arrow for Enter, say) falls back to whatever the system has, so keys are named in words where the fonts have no sign.
